//! 把规划模式和权限参数投影到本次会话。无头规划使用建议模式，MCP 另需解析宿主的沙箱配置。

use crate::cli::args::{Args, planning_mode_from_env};
use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource};
use kiana_config::settings::strict::{StrictDiagnostic, StrictDiagnosticKind};
use kiana_config::settings::{PlanMode, SettingsManager};
use kiana_policy::{
    PermissionEngine, PermissionFlags, PermissionMode, PermissionRule, RuleDecision,
    RuleDiagnostic, RuleDisposition, RuleSeverity, parse_rule_spec,
};
use kiana_sandbox::SandboxManager;
use kiana_session::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolveInputs, resolve_host_sandbox,
};
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use std::path::PathBuf;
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

pub(super) fn mcp_sandbox(
    args: &Args,
    settings_manager: &SettingsManager,
    cwd: &str,
    env: SandboxEnvSnapshot,
) -> Arc<SandboxManager> {
    let (mode, additional_roots) = mcp_permissions(args, settings_manager, cwd);
    let mode = match mode {
        PermissionMode::Default | PermissionMode::BypassPermissions => PermissionMode::Workspace,
        mode => mode,
    };
    let cwd = PathBuf::from(cwd);
    let inputs = SandboxResolveInputs {
        workspace_roots: vec![cwd.clone()],
        cwd,
        additional_roots,
        session_override: Default::default(),
        env,
        platform: SandboxPlatform::current(),
        probe: SandboxProbe::default(),
    };
    resolve_host_sandbox(
        &settings_manager.config_layers(),
        mode,
        &inputs,
        &settings_manager.agent_dir(),
    )
    .manager
    .shared_native_manager()
}
