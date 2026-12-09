use crate::cli::args::{Args, planning_mode_from_env};
use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource};
use kiana_config::settings::strict::{StrictDiagnostic, StrictDiagnosticKind};
use kiana_config::settings::{
    PlanMode, SandboxBackendSetting, SandboxModeSetting, SettingsManager,
};
use kiana_policy::{
    PermissionEngine, PermissionFlags, PermissionMode, PermissionRule, RuleDecision,
    RuleDiagnostic, RuleDisposition, RuleSeverity, parse_rule_spec,
};
use kiana_sandbox::{SandboxBackend, SandboxLaunchConfig, SandboxManager, SandboxPolicy};
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) const HEADLESS_PLAN_WARNING: &str =
    "warning: --plan uses advisory mode in headless sessions";

pub(super) fn legacy_settings_plan_diagnostic(
    settings_manager: &SettingsManager,
) -> Option<StrictDiagnostic> {
    settings_manager
        .resolved()
        .diagnostics()
        .iter()
        .find(|diagnostic| {
            diagnostic.kind == StrictDiagnosticKind::DeprecatedKey
                && diagnostic.key_path == "permissions.mode"
        })
        .cloned()
}

pub(super) fn should_start_in_plan_mode(
    args: &Args,
    mode: PlanMode,
    legacy_settings_plan: bool,
) -> bool {
    mode != PlanMode::Off
        && (args.start_in_plan_mode || (legacy_settings_plan && args.permission_mode.is_none()))
}

/// 把启动覆盖合并进命令行设置层，复用规划目录校验和 managed 锁定规则。
pub(super) fn apply_planning_overrides(
    args: &Args,
    cli_layer: Option<&Arc<ConfigLayer>>,
    headless_plan: bool,
) -> Option<Arc<ConfigLayer>> {
    let env_mode = planning_mode_from_env(
        std::env::var("KIANA_PLANNING").ok().as_deref(),
        std::env::var("KIANA_PLANNING_MODE").ok().as_deref(),
        args.start_in_plan_mode,
    );
    let env_dir = std::env::var("KIANA_PLANS_DIR")
        .ok()
        .filter(|dir| !dir.is_empty());
    let cli_planning = cli_layer.and_then(|layer| layer.value.get("planning"));
    let mode = headless_plan
        .then_some(PlanMode::Advisory)
        .or(args.planning_mode_override)
        .or(env_mode.filter(|_| {
            cli_planning
                .and_then(|value| value.get("planMode"))
                .is_none()
        }));
    let directory = args
        .plans_dir_override
        .as_deref()
        .or(env_dir.as_deref().filter(|_| {
            cli_planning
                .and_then(|value| value.get("plansDirectory"))
                .is_none()
        }));
    if mode.is_none() && directory.is_none() {
        return cli_layer.cloned();
    }

    let mut value = cli_layer.map_or_else(|| serde_json::json!({}), |layer| layer.value.clone());
    if !value["planning"].is_object() {
        value["planning"] = serde_json::json!({});
    }
    if let Some(mode) = mode {
        value["planning"]["planMode"] = serde_json::json!(mode);
    }
    if let Some(directory) = directory {
        value["planning"]["plansDirectory"] = serde_json::json!(directory);
    }
    Some(Arc::new(ConfigLayer::new(
        ConfigLayerSource::CliFlag,
        value,
    )))
}

/// 把 CLI 权限覆盖和启动计划状态叠加到刚创建的会话上。
///
/// settings/env 显式关闭权限时，启动计划模式或指定权限模式会重新启用引擎。
pub(super) fn apply_cli_permission_overrides(
    session: &kiana_session::agent_session::AgentSession,
    args: &Args,
    start_in_plan_mode: bool,
) -> Vec<AgentSessionRuntimeDiagnostic> {
    let mode = if start_in_plan_mode {
        let mut state = session.plan_state();
        if !state.plan_mode {
            state.plan_mode = true;
            state.approved = false;
            session.set_plan_state(state);
        }
        Some(PermissionMode::ReadOnly)
    } else {
        args.permission_mode
    };
    if let Some(mode) = mode {
        session.set_permission_mode(mode);
    }
    // `--add-dir` 改变的是沙箱可写根，与权限层是否启用无关：先应用再判断 rules。
    // 一次批量应用，避免每个目录都重建全部工具定义。
    if !args.add_dirs.is_empty() {
        session.add_permission_directories(args.add_dirs.iter().map(PathBuf::from));
    }
    if session.permissions_disabled() && mode.is_none() {
        return Vec::new();
    }
    let mut rules = Vec::new();
    let mut diagnostics = Vec::new();
    for (decision, specs) in [
        (RuleDecision::Allow, &args.permission_allow),
        (RuleDecision::Deny, &args.permission_deny),
        (RuleDecision::Ask, &args.permission_ask),
    ] {
        for spec in specs {
            let mut outcome = parse_rule_spec(spec, decision);
            if outcome.rule.is_none() && outcome.diagnostics.is_empty() {
                let (severity, disposition) = if decision == RuleDecision::Allow {
                    (RuleSeverity::Warning, RuleDisposition::Dropped)
                } else {
                    outcome.rule = Some(PermissionRule::tool("*", decision));
                    (RuleSeverity::Error, RuleDisposition::DowngradedToGlobal)
                };
                outcome.diagnostics.push(RuleDiagnostic {
                    key_path: String::new(),
                    raw: spec.chars().take(200).collect(),
                    code: "invalid-entry-type".to_owned(),
                    message: "规则文本需要有效的值".to_owned(),
                    severity,
                    disposition,
                });
            }
            diagnostics.extend(outcome.diagnostics.into_iter().map(|diagnostic| {
                let kind = match diagnostic.severity {
                    RuleSeverity::Warning => DiagnosticKind::Warning,
                    RuleSeverity::Error => DiagnosticKind::Error,
                };
                AgentSessionRuntimeDiagnostic::new(kind, diagnostic.summary())
            }));
            rules.extend(outcome.rule);
        }
    }
    if !rules.is_empty() {
        session.add_permission_rules(rules);
    }
    diagnostics
}

/// 权限模式 → MCP stdio 子进程的沙箱策略。
///
/// - `read-only`：`SandboxPolicy::read_only()`；
/// - `bypass`：`SandboxPolicy::danger_full_access()`（权限层已放行，沙箱不再额外限制）；
/// - `workspace` / `default` / `accept-edits`：工作区可写，`--add-dir` 追加为可写根。
pub(super) fn mcp_sandbox_policy_for_mode(
    mode: PermissionMode,
    cwd: &Path,
    add_dirs: &[PathBuf],
) -> SandboxPolicy {
    match mode {
        PermissionMode::ReadOnly => SandboxPolicy::read_only(),
        PermissionMode::BypassPermissions => SandboxPolicy::danger_full_access(),
        PermissionMode::Workspace | PermissionMode::Default | PermissionMode::AcceptEdits => {
            let mut roots = Vec::with_capacity(add_dirs.len() + 1);
            roots.push(cwd.to_path_buf());
            for dir in add_dirs {
                if !roots.contains(dir) {
                    roots.push(dir.clone());
                }
            }
            SandboxPolicy::workspace_write_with_roots(roots)
        }
    }
}

/// 按有效权限模式解析进程级默认 MCP 沙箱策略；`None` 表示不安装。
///
/// 用户显式设置的 `KIANA_SANDBOX_POLICY`（trim 后非空）优先于权限模式；`KIANA_SANDBOX`
/// 显式关闭沙箱（`none` 及同义拼写）时同样不安装，保持 `SandboxManager::from_env` 的
/// 既有语义。两个 env 值由调用方传入，便于单测覆盖而不修改进程环境。
pub(super) fn resolve_mcp_sandbox_policy(
    mode: PermissionMode,
    cwd: &Path,
    add_dirs: &[PathBuf],
    sandbox_policy_env: Option<&str>,
    sandbox_env: Option<&str>,
) -> Option<SandboxPolicy> {
    if sandbox_policy_env.is_some_and(|value| !value.trim().is_empty()) {
        return None;
    }
    let disabled = sandbox_env.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "none" | "off" | "disabled" | "false"
        )
    });
    if disabled {
        return None;
    }
    Some(mcp_sandbox_policy_for_mode(mode, cwd, add_dirs))
}

/// 把 CLI 权限参数转换成权限引擎的覆盖项（与 `apply_cli_permission_overrides` 同一来源）。
fn permission_flags_from_args(args: &Args) -> PermissionFlags {
    PermissionFlags {
        mode: args.permission_mode,
        allow: args.permission_allow.clone(),
        deny: args.permission_deny.clone(),
        ask: args.permission_ask.clone(),
        add_dirs: args.add_dirs.iter().map(PathBuf::from).collect(),
    }
}

/// 在创建会话运行时之前安装进程级默认 MCP 沙箱。
///
/// MCP 内置扩展用 `McpExtensionOptions::default()` 构造，拿不到会话级 manager；这里按
/// 启动期有效权限模式（settings 的 `permissions` + CLI flags，复用
/// `PermissionEngine::from_settings_and_flags`）安装默认值，供
/// `create_default_transport` 在显式 manager 之后、`KIANA_SANDBOX_POLICY` 之前使用。
///
/// `OnceLock` 只接受第一次安装：同一进程多次 `run_main` 时沿用第一次的 manager。
pub(super) fn install_default_mcp_sandbox_for_permissions(
    args: &Args,
    settings_manager: &SettingsManager,
    cwd: &str,
) {
    if kiana_extensions::builtins::default_mcp_sandbox().is_some() {
        return;
    }
    let (mode, add_dirs) = mcp_permissions(args, settings_manager, cwd);
    let sandbox_policy_env =
        std::env::var_os("KIANA_SANDBOX_POLICY").map(|value| value.to_string_lossy().into_owned());
    let sandbox_env =
        std::env::var_os("KIANA_SANDBOX").map(|value| value.to_string_lossy().into_owned());
    let Some(policy) = resolve_mcp_sandbox_policy(
        mode,
        Path::new(cwd),
        &add_dirs,
        sandbox_policy_env.as_deref(),
        sandbox_env.as_deref(),
    ) else {
        return;
    };
    let policy = policy.with_agent_credentials_unreadable(&settings_manager.agent_dir());
    kiana_extensions::builtins::install_default_mcp_sandbox(Arc::new(SandboxManager::new(
        policy, cwd,
    )));
}

fn mcp_permissions(
    args: &Args,
    settings_manager: &SettingsManager,
    cwd: &str,
) -> (PermissionMode, Vec<PathBuf>) {
    let mut flags = permission_flags_from_args(args);
    if should_start_in_plan_mode(
        args,
        settings_manager.get_planning_settings().plan_mode,
        legacy_settings_plan_diagnostic(settings_manager).is_some(),
    ) {
        flags.mode = Some(PermissionMode::ReadOnly);
    }
    let permission_settings = settings_manager.get_settings().raw("permissions");
    let mode = PermissionEngine::from_settings_and_flags(cwd, permission_settings.as_ref(), &flags)
        .map(|engine| engine.mode())
        .unwrap_or_default();
    (mode, flags.add_dirs)
}

pub(super) fn acp_mcp_sandbox(
    args: &Args,
    settings_manager: &SettingsManager,
    cwd: &str,
) -> Arc<SandboxManager> {
    let (mode, add_dirs) = mcp_permissions(args, settings_manager, cwd);
    let sandbox = settings_manager.get_sandbox_settings();
    let restricted_mode =
        if mode == PermissionMode::ReadOnly || sandbox.mode == SandboxModeSetting::ReadOnly {
            PermissionMode::ReadOnly
        } else {
            PermissionMode::Workspace
        };
    let requested_backend = match sandbox.backend {
        SandboxBackendSetting::Bubblewrap => SandboxBackend::Bubblewrap,
        SandboxBackendSetting::Landlock => SandboxBackend::Landlock,
        SandboxBackendSetting::Seatbelt => SandboxBackend::Seatbelt,
        SandboxBackendSetting::Auto | SandboxBackendSetting::None => SandboxBackend::Auto,
    };
    // A single ACP client can open several workspaces in one process. Apply the current
    // workspace's restrictions even when another session installed a different default.
    let policy = mcp_sandbox_policy_for_mode(restricted_mode, Path::new(cwd), &add_dirs)
        .with_network_access(sandbox.network.enabled);
    Arc::new(SandboxManager::from_config(
        policy.with_agent_credentials_unreadable(&settings_manager.agent_dir()),
        PathBuf::from(cwd),
        SandboxLaunchConfig {
            requested_backend,
            bwrap_path: sandbox.bwrap_path,
            ..Default::default()
        },
    ))
}
