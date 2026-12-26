//! 给会话绑定工具可访问的工作区根目录，并用项目根沙箱承接分析不全的命令。

use super::*;
use crate::workspace_confinement::{
    SPACE_COMMAND_SCOPE_NOTICE, SPACE_HIGH_RISK_PROMPT_TAG, SPACE_PATH_DENIAL, WorkspaceConfinement,
};
use kiana_policy::RuleDecision;
use kiana_sandbox::SandboxBackend;
use kiana_sandbox::{SandboxLaunchConfig, SandboxManager, SandboxPolicy};

impl AgentSession {
    /// Binds all session tool calls to the canonical workspace of an authorized Space.
    pub fn confine_tools_to_root(&self, root: PathBuf) {
        *lock(&self.core.workspace_confinement) = Some(WorkspaceConfinement::new(root));
    }
}

impl Core {
    fn active_tool_confinement(&self) -> Option<WorkspaceConfinement> {
        let stored = lock(&self.workspace_confinement).clone()?;
        if let Some(root) = crate::workspace_confinement::current_tool_root_override() {
            return Some(WorkspaceConfinement::new(root));
        }
        Some(stored)
    }

    /// 合并后检查在临时合并树里执行时，把已授权 Space 的根映射到合并树里的对应目录。
    ///
    /// 会话没有绑定 Space 时返回 `None`：检查沿用普通 bash 工具的权限与沙箱边界，
    /// 不额外套一层 Space 限制。
    pub(in crate::agent_session) fn merge_check_confinement_root(
        &self,
        source_root: &Path,
        merged_root: &Path,
    ) -> Option<PathBuf> {
        let merged_root =
            std::fs::canonicalize(merged_root).unwrap_or_else(|_| merged_root.to_path_buf());
        let stored = lock(&self.workspace_confinement).clone()?;
        let stored_root = stored.root();
        let canonical_source = std::fs::canonicalize(source_root).ok();
        let canonical_stored = std::fs::canonicalize(stored_root).ok();
        let relative = [Some(stored_root), canonical_stored.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|base| base.strip_prefix(source_root).ok())
            .or_else(|| {
                canonical_source.as_deref().and_then(|source| {
                    [Some(stored_root), canonical_stored.as_deref()]
                        .into_iter()
                        .flatten()
                        .find_map(|base| base.strip_prefix(source).ok())
                })
            });
        Some(match relative {
            Some(relative) => merged_root.join(relative),
            None => merged_root,
        })
    }

    pub(in crate::agent_session) fn workspace_tool_confinement_refusal(
        &self,
        tool: &str,
        args: JsonValue,
    ) -> Option<String> {
        if self.active_tool_confinement().is_some() {
            let request = self.tool_permission_request(tool, args);
            return self.outer_tool_confinement_refusal(&request);
        }
        None
    }

    pub(super) fn confinement_refusal(&self, request: &PermissionRequest) -> Option<String> {
        let confinement = self.active_tool_confinement()?;
        confinement.refusal(request).map(str::to_owned)
    }

    pub(in crate::agent_session) fn outer_tool_confinement_refusal(
        &self,
        request: &PermissionRequest,
    ) -> Option<String> {
        let confinement = self.active_tool_confinement()?;
        if let Some(reason) = confinement.refusal(request) {
            return Some(reason.to_owned());
        }
        // File tools use the original workspace or an active override. The shell can
        // also have a persisted cwd, which may resolve the same relative paths differently.
        let workspace_cwd = kiana_extensions::current_cwd_override()
            .unwrap_or_else(|| PathBuf::from(self.workspace_execution_cwd()));
        (request.builtin
            && request.command.is_none()
            && request.cwd != workspace_cwd
            && !confinement.allows(&PermissionRequest::from_tool_call(
                &request.tool_name,
                &request.args,
                workspace_cwd,
            )))
        .then(|| SPACE_PATH_DENIAL.to_owned())
    }

    /// Shell commands in an authorized Space whose static impact analysis is incomplete.
    /// They run inside a Space-only sandbox when the host supports one, and otherwise
    /// require a one-time high-risk approval (or an explicit bypass / policy decision).
    pub(in crate::agent_session) fn is_space_unverified_command(
        &self,
        request: &PermissionRequest,
    ) -> bool {
        if self.remote_tools.is_some()
            || !request.builtin
            || request.command.is_none()
            || !request.analysis_incomplete
        {
            return false;
        }
        lock(&self.workspace_confinement)
            .as_ref()
            .is_some_and(|confinement| confinement.contains(&request.cwd))
    }

    pub(in crate::agent_session) fn is_high_risk_space_approval(
        &self,
        request: &PermissionRequest,
    ) -> bool {
        self.is_space_unverified_command(request) && self.space_command_sandbox().is_none()
    }

    /// Space-only project sandbox: writable root is strictly the canonical Space root,
    /// independent of session `addDirs` or widened session sandbox policy.
    pub(in crate::agent_session) fn space_command_sandbox(&self) -> Option<Arc<SandboxManager>> {
        let confinement = lock(&self.workspace_confinement).clone()?;
        #[cfg(test)]
        if let Some(override_value) = lock(&confinement.sandbox_override).clone() {
            return override_value;
        }
        let root = confinement.root().canonicalize().ok()?;
        if let Some(manager) = lock(&confinement.sandbox_cache).clone() {
            return (manager.sandbox_type().is_sandboxed() && manager.is_available())
                .then_some(manager);
        }
        let settings = self.settings_manager.get_sandbox_settings();
        let policy = SandboxPolicy::workspace_write(&root)
            .with_agent_credentials_unreadable(&self.settings_manager.agent_dir());
        let launch_cfg = &lock(&self.sandbox_resolution).launch;
        let launch = SandboxLaunchConfig {
            requested_backend: space_sandbox_backend(settings.backend, launch_cfg),
            bwrap_path: settings
                .bwrap_path
                .clone()
                .or_else(|| launch_cfg.bwrap_path.clone()),
            probe: None,
        };
        let manager = Arc::new(SandboxManager::from_config(policy, root, launch));
        *lock(&confinement.sandbox_cache) = Some(Arc::clone(&manager));
        (manager.sandbox_type().is_sandboxed() && manager.is_available()).then_some(manager)
    }

    #[cfg(test)]
    pub(in crate::agent_session) fn set_space_command_sandbox_override(
        &self,
        override_value: Option<Arc<SandboxManager>>,
    ) {
        let confinement = lock(&self.workspace_confinement).clone();
        if let Some(confinement) = confinement {
            *lock(&confinement.sandbox_override) = Some(override_value);
        }
    }

    /// 为 Space 未知范围命令选择 bash 工具执行器：沙箱可用时强制项目根沙箱；
    /// 沙箱不可用时（已获单次批准或 bypass）显式使用不带沙箱的本地执行器。
    pub(in crate::agent_session) fn space_command_bash_execute(
        &self,
        args: &JsonValue,
    ) -> Option<Arc<dyn kiana_ext_api::tool_types::ToolDefinitionExecute>> {
        if self.remote_tools.is_some() {
            return None;
        }
        let cwd = Self::permission_shell_workdir(
            "bash",
            true,
            args,
            Path::new(self.workspace_execution_cwd()),
        )
        .unwrap_or_else(|| self.bash_cwd_for_spawn());
        let request = PermissionRequest::from_tool_call("bash", args, cwd);
        if !self.is_space_unverified_command(&request) {
            return None;
        }
        let sandbox = self.space_command_sandbox();
        let options = self.builtin_shell_options(sandbox).0;
        Some(
            kiana_tools::bash::create_bash_tool_definition(
                self.workspace_execution_cwd(),
                Some(options),
            )
            .execute,
        )
    }

    /// `execute_bash`（`!cmd` / RPC user_bash）直接执行时的沙箱选择：
    /// 外层 `None` 表示非 Space 未知范围命令，沿用会话默认；`Some(inner)` 表示该命令
    /// 必须使用 `inner` 指定的沙箱（`None` 为单次批准后的本地无沙箱执行）。
    pub(in crate::agent_session) fn space_direct_shell_sandbox(
        &self,
        command: &str,
        cwd: &Path,
    ) -> Option<Option<Arc<SandboxManager>>> {
        if self.remote_tools.is_some() {
            return None;
        }
        let args = serde_json::json!({"command": command});
        let request = PermissionRequest::from_tool_call("bash", &args, cwd);
        self.is_space_unverified_command(&request)
            .then(|| self.space_command_sandbox())
    }

    /// 无权限引擎或策略明确拒绝时，给模型/用户的说明（说明是策略不允许及可以怎么做）。
    pub(in crate::agent_session) fn space_denial_reason(
        &self,
        request: &PermissionRequest,
        reason: &str,
    ) -> String {
        if !self.is_space_unverified_command(request) {
            return reason.to_owned();
        }
        format!(
            "{reason}\n当前权限策略不允许放行这条命令。可以：切换到允许询问的权限模式（如 default/workspace）、移除匹配的 Deny 规则或关闭 permissions.denyInsteadOfPrompting；本机沙箱可用且策略允许时会在沙箱内运行，沙箱不可用时需由用户审批允许一次。"
        )
    }

    pub(in crate::agent_session) fn space_no_engine_refusal(
        &self,
        request: &PermissionRequest,
    ) -> Option<String> {
        if !self.is_high_risk_space_approval(request) {
            return None;
        }
        Some(format!(
            "Permission denied: permissions.mode is off, so no approval can be requested.\n{SPACE_COMMAND_SCOPE_NOTICE}，本机沙箱也不可用，策略不允许静默执行。\n工作目录：{}\n可以：开启权限审批（permissions.mode 设为 default/workspace）后由用户批准一次，或启用本机沙箱（如 bubblewrap/seatbelt）。",
            request.cwd.display()
        ))
    }

    pub(in crate::agent_session) fn space_prompt_reason(&self) -> String {
        format!(
            "{SPACE_HIGH_RISK_PROMPT_TAG}: {SPACE_COMMAND_SCOPE_NOTICE} 本机沙箱不可用，命令将在当前用户权限下直接运行，只允许本次批准一次。请核对完整命令和工作目录。"
        )
    }

    pub(in crate::agent_session) fn space_decision(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        decision: PermissionDecision,
    ) -> PermissionDecision {
        if !self.is_space_unverified_command(request) {
            return decision;
        }
        if let PermissionDecision::Deny { reason } = decision {
            let reason = self.space_denial_reason(request, &reason);
            return PermissionDecision::Deny { reason };
        }
        if self.space_command_sandbox().is_some() {
            if decision.is_ask() && !explicit_ask_or_protected(engine, request) {
                return PermissionDecision::Allow {
                    reason: "allowed inside the Space project sandbox".into(),
                };
            }
            return decision;
        }
        if matches!(decision, PermissionDecision::Allow { .. }) && engine.mode().is_bypass() {
            return decision;
        }
        PermissionDecision::Ask {
            prompt: format!(
                "{}\n\n命令：{}\n工作目录：{}\n{}",
                request.approval_summary(),
                request.command.as_deref().unwrap_or_default(),
                request.cwd.display(),
                self.space_prompt_reason()
            ),
            reason: self.space_prompt_reason(),
        }
    }

    pub(in crate::agent_session) fn bash_sandbox_disabled_refusal(
        &self,
        request: &PermissionRequest,
    ) -> Option<String> {
        if self.is_space_unverified_command(request) && self.space_command_sandbox().is_some() {
            return None;
        }
        (self.remote_tools.is_none()
            && self
                .sandbox_manager()
                .as_deref()
                .is_some_and(super::setup::shell_sandbox_is_disabled))
        .then(|| super::setup::SHELL_SANDBOX_DISABLED.to_owned())
    }
}

fn space_sandbox_backend(
    setting: kiana_config::settings::SandboxBackendSetting,
    launch: &SandboxLaunchConfig,
) -> SandboxBackend {
    use kiana_config::settings::SandboxBackendSetting as Setting;
    match setting {
        // settings 未显式指定后端时，沿用会话已解析的后端（包含 KIANA_SANDBOX=none 的关闭意图）。
        Setting::Auto => launch.requested_backend,
        Setting::Bubblewrap => SandboxBackend::Bubblewrap,
        Setting::Landlock => SandboxBackend::Landlock,
        Setting::Seatbelt => SandboxBackend::Seatbelt,
        Setting::None => SandboxBackend::None,
    }
}

fn explicit_ask_or_protected(engine: &PermissionEngine, request: &PermissionRequest) -> bool {
    if request.paths.iter().any(|path| {
        path.components()
            .any(|part| part.as_os_str() == ".git" || part.as_os_str() == ".kiana")
    }) {
        return true;
    }
    let policy = engine.policy();
    policy
        .rules
        .iter()
        .any(|rule| rule.decision() == RuleDecision::Ask && rule.matches(request))
}
