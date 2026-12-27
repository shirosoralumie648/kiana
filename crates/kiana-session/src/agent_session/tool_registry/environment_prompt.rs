//! 主会话系统提示词的 `environment` 动态段。
//!
//! 只读取当前实际生效的权限、沙箱、网络、审批、模型与项目信任状态，渲染成
//! 纯文本事实。敏感字段（模型 `base_url`/`headers`、代理 endpoint/账号、
//! 环境变量值、shell 前缀）不进入这里。

use chrono::{Local, Offset};
use kiana_core::shell::get_shell_config;
use kiana_sandbox::{NetworkPolicy, SandboxReadScope, SandboxSummary};

use super::*;

const MAX_PATHS: usize = 16;
const MAX_DOMAINS: usize = 24;
const MAX_WORKFLOWS: usize = 32;
const MAX_WORKFLOW_BYTES: u64 = 1024 * 1024;

struct EnvironmentFacts {
    date: String,
    utc_offset: String,
    os: &'static str,
    arch: &'static str,
    family: &'static str,
    shell: Option<String>,
    working_directory: String,
    workspace_root: String,
    permission: PermissionFacts,
    sandbox: SandboxFacts,
    approvals: ApprovalFacts,
    model: Option<String>,
    project_trusted: bool,
    workflows: Vec<(String, String)>,
}

struct PermissionFacts {
    enabled: bool,
    disabled: bool,
    mode: Option<PermissionMode>,
    workspace_roots: Vec<String>,
    approved_domains: Vec<String>,
    shell_network_granted: bool,
    bypass_disabled: bool,
}

struct SandboxFacts {
    mode: String,
    requested_mode: String,
    backend: String,
    requested_backend: String,
    platform: String,
    available: bool,
    degradation: Option<DegradationFacts>,
    read_scope: SandboxReadScope,
    writable_roots: Vec<String>,
    read_only_subpaths: Vec<String>,
    read_only_enforced: Option<bool>,
    unreadable_paths: Vec<String>,
    application_path_guards_only: bool,
    network: NetworkFacts,
    managed_proxy_allowed: Vec<String>,
    managed_proxy_denied: Vec<String>,
    private_temp: bool,
    temp_dir: String,
}

struct DegradationFacts {
    expected: String,
    actual: String,
    unprotected_subpaths: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NetworkFacts {
    Unavailable,
    Disabled,
    ManagedProxy,
    FullAccess,
}

struct ApprovalFacts {
    source: ApprovalSource,
    questions_available: bool,
    unattended: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApprovalSource {
    ExternalHandler,
    InteractiveUi,
    AutoApproveAsk,
    None,
}

pub(super) fn environment_prompt_section(core: &Core) -> String {
    render_environment_section(&collect_environment_facts(core))
}

fn collect_environment_facts(core: &Core) -> EnvironmentFacts {
    let now = Local::now();
    let model = core
        .routed_model()
        .map(|routed| routed.model)
        .or_else(|| core.current_model())
        .map(|model| model_label(&model));
    EnvironmentFacts {
        date: now.format("%Y-%m-%d").to_string(),
        utc_offset: format_utc_offset(now.offset().local_minus_utc()),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        family: std::env::consts::FAMILY,
        shell: resolved_shell(core),
        working_directory: display_text(&core.session_cwd()),
        workspace_root: display_text(core.workspace_execution_cwd()),
        permission: collect_permission_facts(core),
        sandbox: collect_sandbox_facts(core),
        approvals: collect_approval_facts(core),
        model,
        project_trusted: core.settings_manager.is_project_trusted(),
        workflows: collect_workflow_facts(core),
    }
}
/// 列出项目 `.kiana/workflows/*.yaml` 的名字和描述，让模型知道有哪些流程可让用户运行。
fn collect_workflow_facts(core: &Core) -> Vec<(String, String)> {
    if !core.settings_manager.is_project_trusted() {
        return Vec::new();
    }
    let dir = Path::new(&core.with_session(|m| m.get_cwd().to_owned())).join(".kiana/workflows");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut workflows: Vec<(String, String)> = entries
        .flatten()
        .filter_map(|entry| workflow_facts(&entry.path()))
        .take(MAX_WORKFLOWS)
        .collect();
    workflows.sort_by(|left, right| left.0.cmp(&right.0));
    workflows
}
fn workflow_facts(path: &Path) -> Option<(String, String)> {
    if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
        return None;
    }
    let name = path.file_stem()?.to_str()?;
    let text = crate::work_engine::storage::read_text(path, MAX_WORKFLOW_BYTES).ok()?;
    let definition = crate::workflow::WorkflowDefinition::from_yaml(&text).ok()?;
    if definition.id() != name {
        return None;
    }
    let description = definition
        .as_value()
        .get("description")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or("（没有描述）");
    Some((display_text(name), display_text(description)))
}
fn collect_permission_facts(core: &Core) -> PermissionFacts {
    let engine = lock(&core.permissions).clone();
    let Some(engine) = engine else {
        return PermissionFacts {
            enabled: false,
            disabled: core.permissions_disabled,
            mode: None,
            workspace_roots: Vec::new(),
            approved_domains: Vec::new(),
            shell_network_granted: false,
            bypass_disabled: false,
        };
    };
    let policy = engine.policy();
    let cwd = Path::new(core.workspace_execution_cwd());
    PermissionFacts {
        enabled: true,
        disabled: false,
        mode: Some(engine.mode()),
        workspace_roots: path_strings(&policy.workspace_roots),
        approved_domains: host_patterns(&engine.all_network_domain_patterns()),
        shell_network_granted: engine.shell_network_allowed(cwd),
        bypass_disabled: engine.bypass_permissions_disabled(),
    }
}

fn collect_sandbox_facts(core: &Core) -> SandboxFacts {
    let resolution = lock(&core.sandbox_resolution).clone();
    let status = resolution.status.clone();
    let summary = effective_sandbox_summary(&resolution);
    let network = match summary.network.as_ref() {
        None => NetworkFacts::Unavailable,
        Some(NetworkPolicy::Disabled) => NetworkFacts::Disabled,
        Some(NetworkPolicy::ProxyOnly { .. }) => NetworkFacts::ManagedProxy,
        Some(NetworkPolicy::FullAccess) => NetworkFacts::FullAccess,
    };
    SandboxFacts {
        mode: display_text(status.mode),
        requested_mode: display_text(status.requested_mode),
        backend: display_text(status.backend),
        requested_backend: display_text(status.requested_backend),
        platform: display_text(status.platform),
        available: status.available,
        degradation: status
            .degradation
            .as_ref()
            .map(|degradation| DegradationFacts {
                expected: display_text(degradation.expected),
                actual: display_text(degradation.actual),
                unprotected_subpaths: path_strings(&degradation.unprotected_subpaths),
            }),
        read_scope: summary.read_scope,
        writable_roots: path_strings(&summary.writable_roots),
        read_only_subpaths: path_strings(&summary.read_only_subpaths),
        read_only_enforced: summary.protects_read_only_subpaths,
        unreadable_paths: path_strings(&summary.unreadable_paths),
        application_path_guards_only: summary.application_path_guards_only,
        network,
        managed_proxy_allowed: host_patterns(&summary.managed_proxy_allowed_domains),
        managed_proxy_denied: host_patterns(&summary.managed_proxy_denied_domains),
        private_temp: summary.private_temp,
        temp_dir: display_text(&std::env::temp_dir().to_string_lossy()),
    }
}

/// 可用后端直接读取 `SandboxManager::summary()`；不可用时按同样语义构造失败关闭
/// 摘要，避免把配置的边界误报成实际生效的边界。
fn effective_sandbox_summary(resolution: &SandboxResolution) -> SandboxSummary {
    if let Ok(manager) = resolution.manager.native_manager() {
        return manager.summary();
    }
    let manager = &resolution.manager;
    let mut summary = resolution.policy.summary();
    summary.available = Some(false);
    summary.degraded = manager.degradation().is_some();
    summary.protects_read_only_subpaths = Some(manager.enforces_read_only_subpaths());
    summary.private_temp = false;
    summary.read_scope = SandboxReadScope::NoExecution;
    summary.network = None;
    summary
}

fn collect_approval_facts(core: &Core) -> ApprovalFacts {
    let unattended = core.is_unattended();
    let ui = lock(&core.extension_ui_context).clone();
    let live_ui = ui
        .as_ref()
        .is_some_and(|ui| !kiana_extensions::runner::noop_ui::is_no_op_ui_context(ui));
    let source = if lock(&core.external_permission_handler).is_some() {
        ApprovalSource::ExternalHandler
    } else if live_ui {
        ApprovalSource::InteractiveUi
    } else if ui.is_none() && core.auto_approve_ask.load(Ordering::SeqCst) {
        ApprovalSource::AutoApproveAsk
    } else {
        ApprovalSource::None
    };
    ApprovalFacts {
        source,
        questions_available: live_ui && !unattended,
        unattended,
    }
}

fn resolved_shell(core: &Core) -> Option<String> {
    let shell_path = core.settings_manager.get_shell_path();
    get_shell_config(shell_path.as_deref())
        .ok()
        .map(|config| display_text(&config.shell))
}

fn render_environment_section(facts: &EnvironmentFacts) -> String {
    let mut lines = Vec::new();
    lines.push(
        "Environment facts currently in effect for this session (treat these as current; do not guess from training data):"
            .to_string(),
    );
    lines.push(format!(
        "Current date: {} (local timezone {})",
        facts.date, facts.utc_offset
    ));
    lines.push(format!(
        "Operating system: {} ({}, {})",
        facts.os, facts.arch, facts.family
    ));
    match &facts.shell {
        Some(shell) => lines.push(format!("Shell: {shell}")),
        None => {
            lines.push("Shell: unavailable (no shell executable could be resolved)".to_string())
        }
    }
    lines.push(format!("Working directory: {}", facts.working_directory));
    lines.push(format!("Workspace root: {}", facts.workspace_root));
    push_permission_lines(&mut lines, &facts.permission);
    push_sandbox_lines(&mut lines, &facts.sandbox);
    push_approval_lines(&mut lines, &facts.approvals);
    match &facts.model {
        Some(model) => lines.push(format!("Current model: {model}")),
        None => lines.push("Current model: none selected".to_string()),
    }
    if facts.project_trusted {
        lines.push("Project trust: trusted — project resources are loaded.".to_string());
    } else {
        lines.push(
            "Project trust: untrusted — project .kiana settings, agents, hooks, MCP servers, extensions, skills, prompt templates, themes, SYSTEM.md/APPEND_SYSTEM.md, and project instruction files such as AGENTS.md are not loaded; global resources still apply. Use --approve to trust this run or /trust in an interactive session."
                .to_string(),
        );
    }
    push_workflow_lines(&mut lines, &facts.workflows);
    lines.push(
        "If a tool or command is blocked or denied: do not retry by switching paths, tools, or arguments, do not disable the sandbox or bypass approval, and do not repeatedly retry network operations the sandbox blocks. Report the block accurately and continue with what is allowed."
            .to_string(),
    );
    lines.join("\n")
}

fn push_workflow_lines(lines: &mut Vec<String>, workflows: &[(String, String)]) {
    if workflows.is_empty() {
        return;
    }
    let entries = workflows
        .iter()
        .map(|(name, description)| format!("{name} — {description}"))
        .collect::<Vec<_>>()
        .join("; ");
    lines.push(format!("Project workflows (.kiana/workflows): {entries}"));
    lines.push(
        "When the user says to follow a project workflow, first explain its steps and have them run `/flow run <name>` to preview (use `/flow preview <name>` to see the steps first), then `/flow run --yes <name>` to start."
            .to_string(),
    );
}

fn push_permission_lines(lines: &mut Vec<String>, permission: &PermissionFacts) {
    if let Some(mode) = permission.mode {
        lines.push(format!(
            "Permission mode: {} — {}",
            mode.as_str(),
            mode.description()
        ));
    } else if permission.disabled {
        lines.push(
            "Permission mode: disabled — permission checks are turned off for this session."
                .to_string(),
        );
    } else {
        lines.push("Permission mode: unavailable — no permission engine is installed.".to_string());
    }
    if permission.enabled {
        lines.push(format!(
            "Permission workspace roots: {}",
            join_limited(&permission.workspace_roots, MAX_PATHS)
        ));
        if permission.bypass_disabled {
            lines.push("Managed policy disables bypass mode.".to_string());
        }
        lines.push(format!(
            "Approved network domains (permission grants): {}",
            join_limited(&permission.approved_domains, MAX_DOMAINS)
        ));
        lines.push(format!(
            "Direct shell network grant for this workspace: {}",
            if permission.shell_network_granted {
                "granted"
            } else {
                "not granted"
            }
        ));
    }
}

fn push_sandbox_lines(lines: &mut Vec<String>, sandbox: &SandboxFacts) {
    lines.push(format!(
        "Sandbox: mode {} (requested: {}), backend {} (requested: {}), platform {}, status {}",
        sandbox.mode,
        sandbox.requested_mode,
        sandbox.backend,
        sandbox.requested_backend,
        sandbox.platform,
        if sandbox.available {
            "available"
        } else {
            "unavailable"
        }
    ));
    if let Some(degradation) = &sandbox.degradation {
        lines.push(format!(
            "Sandbox degradation: expected {}, actual {}",
            degradation.expected, degradation.actual
        ));
        if !degradation.unprotected_subpaths.is_empty() {
            lines.push(format!(
                "Sandbox unprotected subpaths: {}",
                join_limited(&degradation.unprotected_subpaths, MAX_PATHS)
            ));
        }
    }
    if !sandbox.available {
        lines.push(
            "Sandbox unavailable: sandboxed commands are blocked (fail-closed); commands and edits that require the sandbox will not run until a backend is available."
                .to_string(),
        );
    }
    lines.push(format!(
        "Filesystem read scope: {}",
        read_scope_label(sandbox.read_scope)
    ));
    if sandbox.available {
        lines.push(format!(
            "Writable roots: {}",
            join_limited(&sandbox.writable_roots, MAX_PATHS)
        ));
    } else {
        lines.push(format!(
            "Configured writable roots (not enforced while the sandbox is unavailable): {}",
            join_limited(&sandbox.writable_roots, MAX_PATHS)
        ));
    }
    let mut read_only = format!(
        "Read-only subpaths: {}",
        join_limited(&sandbox.read_only_subpaths, MAX_PATHS)
    );
    if !sandbox.read_only_subpaths.is_empty() && sandbox.read_only_enforced == Some(false) {
        read_only.push_str(" (configured, but this backend does not enforce read-only subpaths)");
    }
    lines.push(read_only);
    lines.push(format!(
        "Unreadable paths: {}",
        join_limited(&sandbox.unreadable_paths, MAX_PATHS)
    ));
    if sandbox.application_path_guards_only {
        lines.push(
            "File tools still enforce path guards even though child processes are not OS-isolated."
                .to_string(),
        );
    }
    if sandbox.private_temp {
        lines.push(format!(
            "Temp directory: {} (sandboxed commands use a private temporary directory; file tools use this host path)",
            sandbox.temp_dir
        ));
    } else {
        lines.push(format!("Temp directory: {}", sandbox.temp_dir));
    }
    match sandbox.network {
        NetworkFacts::Unavailable => {
            lines.push("Sandbox network: unavailable (sandboxed commands are blocked).".to_string())
        }
        NetworkFacts::Disabled => lines.push(
            "Sandbox network: disabled — sandboxed commands cannot reach the network; do not retry network operations expecting them to succeed."
                .to_string(),
        ),
        NetworkFacts::ManagedProxy => {
            lines.push(
                "Sandbox network: managed proxy with a host-only allowlist; only allowed domains are reachable."
                    .to_string(),
            );
            lines.push(format!(
                "Sandbox proxy allowed domains: {}",
                join_limited(&sandbox.managed_proxy_allowed, MAX_DOMAINS)
            ));
            lines.push(format!(
                "Sandbox proxy denied domains: {}",
                join_limited(&sandbox.managed_proxy_denied, MAX_DOMAINS)
            ));
        }
        NetworkFacts::FullAccess => lines.push(
            "Sandbox network: full access — the sandbox does not restrict network; the permission layer may still ask before network commands."
                .to_string(),
        ),
    }
}

fn push_approval_lines(lines: &mut Vec<String>, approvals: &ApprovalFacts) {
    match approvals.source {
        ApprovalSource::ExternalHandler => lines.push(
            "Permission approvals: an external approval handler receives permission prompts and can approve or deny them."
                .to_string(),
        ),
        ApprovalSource::InteractiveUi => lines.push(
            "Permission approvals: an interactive user is attached and can approve or deny permission prompts."
                .to_string(),
        ),
        ApprovalSource::AutoApproveAsk => lines.push(
            "Permission approvals: no interactive user is available; automatic approval of ordinary Ask prompts is enabled, but high-risk approvals are still denied."
                .to_string(),
        ),
        ApprovalSource::None => lines.push(
            "Permission approvals: no interactive user and no external approval handler can approve; prompts that need approval are denied."
                .to_string(),
        ),
    }
    if approvals.questions_available {
        lines.push("AskUserQuestion: available (an interactive user can answer).".to_string());
    } else if approvals.unattended {
        lines.push(
            "AskUserQuestion: unavailable (unattended run; no interactive user can answer). When information is missing, proceed with the most reasonable default and list every decision under `我替你决定了什么` at the end of your final response; never take a dangerous action on your own (deleting data, spending money, or anything irreversible)."
                .to_string(),
        );
    } else {
        lines.push(
            "AskUserQuestion: unavailable (no interactive UI is attached to answer).".to_string(),
        );
    }
}

fn read_scope_label(scope: SandboxReadScope) -> &'static str {
    match scope {
        SandboxReadScope::Policy => "configured policy paths",
        SandboxReadScope::HostExceptDenied => "host filesystem except denied and unreadable paths",
        SandboxReadScope::LandlockAllowlist => {
            "Landlock allowlist (only configured paths are readable)"
        }
        SandboxReadScope::Unrestricted => "unrestricted (no OS sandbox backend)",
        SandboxReadScope::NoExecution => "no execution (sandbox backend unavailable)",
    }
}

fn model_label(model: &Model) -> String {
    let id = if model.provider.is_empty() {
        display_text(&model.id)
    } else {
        format!(
            "{}/{}",
            display_text(&model.provider),
            display_text(&model.id)
        )
    };
    let name = display_text(&model.name);
    if name.is_empty() || name == model.id || name == id {
        id
    } else {
        format!("{id} ({name})")
    }
}

fn format_utc_offset(offset_seconds: i32) -> String {
    if offset_seconds == 0 {
        return "UTC".to_string();
    }
    let sign = if offset_seconds < 0 { '-' } else { '+' };
    let absolute = offset_seconds.unsigned_abs();
    format!(
        "UTC{sign}{:02}:{:02}",
        absolute / 3600,
        (absolute % 3600) / 60
    )
}

fn path_strings(paths: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = paths
        .iter()
        .map(|path| display_text(&path.to_string_lossy()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// 只保留域名模式（精确 host 或 `*`/`**.` 通配），丢弃 URL、凭据、端口与路径。
fn host_patterns(patterns: &[String]) -> Vec<String> {
    let mut out: Vec<String> = patterns
        .iter()
        .map(|pattern| pattern.trim().to_ascii_lowercase())
        .filter(|pattern| is_host_pattern(pattern))
        .collect();
    out.sort();
    out.dedup();
    out
}

fn is_host_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.len() <= 253
        && !pattern.contains("..")
        && pattern
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'*'))
}

fn join_limited(items: &[String], limit: usize) -> String {
    if items.is_empty() {
        return "(none)".to_string();
    }
    let shown = items
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > limit {
        format!("{shown} (+{} more)", items.len() - limit)
    } else {
        shown
    }
}

fn display_text(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { '?' } else { ch })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_offsets_render_with_sign_and_minutes() {
        assert_eq!(format_utc_offset(0), "UTC");
        assert_eq!(format_utc_offset(8 * 3600), "UTC+08:00");
        assert_eq!(format_utc_offset(-3 * 3600 - 30 * 60), "UTC-03:30");
    }

    #[test]
    fn host_patterns_drop_credentials_urls_and_ports() {
        let patterns = vec![
            "example.com".to_string(),
            "*.Example.com".to_string(),
            "user:secret@proxy.example.com".to_string(),
            "https://evil.example/path".to_string(),
            "host.example:8080".to_string(),
            "a b.example".to_string(),
            "**.internal.example".to_string(),
            "example.com".to_string(),
        ];
        assert_eq!(
            host_patterns(&patterns),
            vec![
                "**.internal.example".to_string(),
                "*.example.com".to_string(),
                "example.com".to_string(),
            ]
        );
    }

    #[test]
    fn limited_lists_report_the_omitted_count() {
        let items: Vec<String> = (0..5).map(|index| format!("item-{index}")).collect();
        assert_eq!(join_limited(&[], 3), "(none)");
        assert_eq!(join_limited(&items, 3), "item-0, item-1, item-2 (+2 more)");
    }

    #[test]
    fn model_label_uses_only_provider_id_and_name() {
        let mut model = Model::default();
        model.provider = "faux".into();
        model.id = "model-1".into();
        model.name = "Faux Model".into();
        model.base_url = "https://user:secret@proxy.example".into();
        assert_eq!(model_label(&model), "faux/model-1 (Faux Model)");
        model.name = "model-1".into();
        assert_eq!(model_label(&model), "faux/model-1");
    }

    #[test]
    fn read_scopes_and_display_text_are_safe() {
        assert_eq!(
            read_scope_label(SandboxReadScope::NoExecution),
            "no execution (sandbox backend unavailable)"
        );
        assert_eq!(display_text("a\nb\tc"), "a?b?c");
    }
}
