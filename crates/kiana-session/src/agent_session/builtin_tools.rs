//! 维护执行策略、沙箱与会话内置工具定义，并提供配置诊断。
//! 权限设置和工具表刷新流程使用这些方法更新执行环境。

use std::sync::Weak;

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_config::settings::schema::FindSortSetting;
use kiana_config::settings::{IdeDiffTool, PlanTracking, ReadOnlyShellSettings};
use kiana_ext_api::tool_types::{ToolDefinitionExecute, ToolExposure};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_permissions::ReadOnlyShellConfig;
use kiana_tools::bash::{
    BashExecOptions, BashExecResult, BashOperationError, BashOperations,
    create_bash_tool_definition,
};
use kiana_tools::diff_presenter::{DiffPresentOutcome, DiffPresentRequest, DiffPresenter};
use kiana_tools::find::{DEFAULT_MAX_SCAN_ENTRIES, FindSortOrder, PathFilter};
use kiana_tools::index::{
    FindToolOptions, GrepToolOptions, LsToolOptions, LspToolOptions, NotebookEditToolOptions,
};

use super::setup::{SHELL_SANDBOX_DISABLED, shell_sandbox_is_disabled};
use super::*;
use crate::integrations::ide::{IdeDiffOutcome, IdeDiffRequest, IdeIntegrationError};
use crate::subagent::task_tool::{TASK_TOOL_NAME, create_task_tool_family};

const TASK_TOOLS_UNAVAILABLE: &str = "planning.task_tools_unavailable";

struct DisabledSandboxShellOperations;

impl BashOperations for DisabledSandboxShellOperations {
    fn exec<'a>(
        &'a self,
        _command: &'a str,
        _cwd: &'a str,
        _options: BashExecOptions<'a>,
    ) -> BoxFuture<'a, Result<BashExecResult, Box<dyn std::error::Error + Send + Sync>>> {
        let error: Box<dyn std::error::Error + Send + Sync> =
            Box::new(BashOperationError::new(SHELL_SANDBOX_DISABLED));
        Box::pin(std::future::ready(Err(error)))
    }
}

struct SessionIdeDiffPresenter {
    core: Weak<Core>,
}

#[async_trait::async_trait]
impl DiffPresenter for SessionIdeDiffPresenter {
    async fn present(
        &self,
        request: DiffPresentRequest,
        cancel: &CancellationToken,
    ) -> DiffPresentOutcome {
        let unavailable = DiffPresentOutcome::Unavailable {
            fallback_reason: "unavailable",
        };
        let Some(core) = self.core.upgrade() else {
            return unavailable;
        };
        if request.read_only
            || core.settings_manager.get_ide_settings().diff_tool == IdeDiffTool::Native
        {
            return unavailable;
        }
        let Some(runtime) = lock(&core.ide_runtime).clone() else {
            return unavailable;
        };
        let request = IdeDiffRequest {
            path: request.path.to_string_lossy().into_owned(),
            old_content: request.old_content,
            new_content: request.new_content,
            read_only: request.read_only,
        };
        match runtime.open_diff(request, cancel).await {
            Ok(IdeDiffOutcome::Accepted { content }) => DiffPresentOutcome::Accepted { content },
            Ok(IdeDiffOutcome::Rejected) => DiffPresentOutcome::Rejected,
            Err(IdeIntegrationError::Cancelled) => DiffPresentOutcome::Cancelled,
            Err(IdeIntegrationError::TimedOut { .. }) => DiffPresentOutcome::Unavailable {
                fallback_reason: "timeout",
            },
            Err(IdeIntegrationError::Transport(_) | IdeIntegrationError::Protocol(_)) => {
                DiffPresentOutcome::Unavailable {
                    fallback_reason: "transport",
                }
            }
            Err(
                IdeIntegrationError::NotConnected
                | IdeIntegrationError::NoLockfile
                | IdeIntegrationError::ReadOnlyDiff,
            ) => unavailable,
        }
    }
}

struct SessionBashExecute {
    core: Weak<Core>,
    policy: Arc<ExecutionPolicy>,
    inner: Arc<dyn ToolDefinitionExecute>,
}

impl ToolDefinitionExecute for SessionBashExecute {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
        ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        let replacement = self.core.upgrade().and_then(|core| {
            // 同一批次可能在 EnterPlanMode 后执行 bash，此时工具注册表仍持有旧定义。
            (!Arc::ptr_eq(&self.policy, &core.execution_policy())).then(|| {
                create_bash_tool_definition(core.cwd.clone(), core.builtin_tool_options().bash)
                    .execute
            })
        });
        Box::pin(async move {
            let execute = replacement.as_ref().unwrap_or(&self.inner);
            execute
                .execute(tool_call_id, params, signal, on_update, ctx)
                .await
        })
    }
}

impl Core {
    pub(super) fn execution_policy(&self) -> Arc<ExecutionPolicy> {
        let _snapshot = lock(&self.sandbox_resolution);
        lock(&self.execution_policy).clone()
    }

    pub(super) fn sandbox_manager(&self) -> Option<Arc<SandboxManager>> {
        let _snapshot = lock(&self.sandbox_resolution);
        lock(&self.sandbox).clone()
    }

    fn resolve_execution_policy(
        &self,
        session_override: &SandboxSessionOverride,
    ) -> SandboxResolution {
        let layers = lock(&self.workspace_config_layers).clone();
        let engine = lock(&self.permissions).clone();
        let additional = lock(&self.additional_writable_roots).clone();
        sandbox_config::resolve_on_host(
            &layers,
            engine.as_deref(),
            &self.cwd,
            &additional,
            session_override,
        )
    }

    fn refresh_execution_policy(&self, mut resolution: SandboxResolution) {
        let policy = Arc::new(resolution.execution_policy.clone());
        let sandbox = resolution.execution_manager();
        let mut snapshot = lock(&self.sandbox_resolution);
        resolution.inherit_degradation_events(&snapshot);
        *lock(&self.execution_policy) = policy;
        *lock(&self.sandbox) = sandbox;
        *snapshot = resolution;
    }

    /// 工具定义捕获执行策略与 manager，因此解析更新后须同步重建。
    pub(super) fn refresh_execution_policy_and_tools(&self) {
        {
            let session_override = lock(&self.sandbox_override);
            self.refresh_execution_policy(self.resolve_execution_policy(&session_override));
        }
        self.refresh_runner_shell_cwd();
        self.rebuild_builtin_tool_definitions();
        self.emit_sandbox_degradation();
    }

    pub(super) fn update_sandbox_override(
        &self,
        change: impl FnOnce(&mut SandboxSessionOverride),
        validate: impl FnOnce(&SandboxResolution) -> Result<(), String>,
    ) -> Result<SandboxStatus, String> {
        let status = {
            let _workspace_edit = lock(&self.workspace_edit_lock);
            let mut session_override = lock(&self.sandbox_override);
            let mut candidate = session_override.clone();
            change(&mut candidate);
            let resolution = self.resolve_execution_policy(&candidate);
            validate(&resolution)?;
            let status = resolution.status.clone();
            *session_override = candidate;
            self.refresh_execution_policy(resolution);
            status
        };
        self.refresh_runner_shell_cwd();
        self.rebuild_builtin_tool_definitions();
        self.emit_sandbox_degradation();
        Ok(status)
    }

    /// 按当前 shell 设置与权限根刷新工具上下文的 cwd 绑定。
    pub(super) fn refresh_runner_shell_cwd(&self) {
        let runner = lock(&self.extension_runner).clone();
        let Some(runner) = runner else {
            return;
        };
        if self.settings_manager.get_shell_settings().persist_cwd {
            runner.set_shell_cwd(Arc::clone(&self.shell_cwd), self.bash_cwd_roots());
        } else {
            runner.clear_shell_cwd();
        }
    }

    /// 从会话启动目录和当前权限配置收集 bash cwd 可以停留的根目录。
    pub(super) fn bash_cwd_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![PathBuf::from(&self.cwd)];
        roots.extend(lock(&self.additional_writable_roots).iter().cloned());
        if let Some(engine) = lock(&self.permissions).as_ref() {
            roots.extend(engine.policy().workspace_roots.iter().cloned());
        }
        roots.sort();
        roots.dedup();
        roots
    }

    /// 读取通过工作区校验的启动目录，由内建 bash 工具负责写回重置并提示。
    pub(super) fn bash_cwd_for_spawn(&self) -> PathBuf {
        if self.settings_manager.get_shell_settings().persist_cwd {
            self.shell_cwd.current_or_initial(&self.bash_cwd_roots())
        } else {
            PathBuf::from(&self.cwd)
        }
    }

    /// 对枚举得到的实际路径应用当前会话的凭据地板与读取规则。
    fn builtin_read_path_filter(&self) -> PathFilter {
        let core = lock(&self.self_ref).clone();
        Arc::new(move |path| {
            let Some(core) = core.upgrade() else {
                return false;
            };
            let engine = lock(&core.permissions).clone();
            let allow_bypass = engine
                .as_ref()
                .is_some_and(|engine| engine.mode().is_bypass());
            if !allow_bypass
                && kiana_permissions::sensitive_path_reason(path, &core.bash_cwd_roots()).is_some()
            {
                return false;
            }
            let Some(engine) = engine else {
                return true;
            };
            // 保留扫描器返回的路径，避免再次按模型输入的路径语法变换文件名。
            let mut request =
                PermissionRequest::from_tool_call("read", &JsonValue::Null, &core.cwd);
            request.paths.push(path.to_owned());
            !matches!(engine.evaluate(&request), PermissionDecision::Deny { .. })
        })
    }

    /// 内建工具的构造选项：read/write/edit 共用会话读记录表，write/edit/bash 共用
    /// 同一份执行策略。
    fn builtin_tool_options(&self) -> ToolsOptions {
        let read_state = Arc::clone(&self.read_state);
        let (execution_policy, sandbox) = {
            let _snapshot = lock(&self.sandbox_resolution);
            (
                lock(&self.execution_policy).clone(),
                lock(&self.sandbox).clone(),
            )
        };
        let shell_settings = self.settings_manager.get_shell_settings();
        let shell_path = shell_settings.path.clone();
        let timeout_policy = kiana_tools::bash::TimeoutPolicy::from_shell_settings(&shell_settings);
        let shell_snapshot = self
            .shell_snapshot
            .get_or_init(|| ShellSnapshot::from_settings(&shell_settings.snapshot).map(Arc::new))
            .clone();
        // `BashToolOptions::sandbox = None` 的含义是“由 KIANA_SANDBOX_POLICY 决定”，
        // 不是“明确不隔离”。会话策略若已经是 DangerFullAccess（例如 bypass 模式），
        // 必须显式给一个不带沙箱的执行器，否则工具会绕过会话策略重新读环境变量。
        let disabled_sandbox = sandbox.as_deref().is_some_and(shell_sandbox_is_disabled);
        let bash_operations: Option<Arc<dyn BashOperations>> = if disabled_sandbox {
            Some(Arc::new(DisabledSandboxShellOperations))
        } else if sandbox.is_none() {
            Some(
                kiana_tools::bash::create_local_bash_operations_with_snapshot(
                    shell_path.as_deref(),
                    shell_snapshot.clone(),
                ),
            )
        } else {
            None
        };
        // PowerShell 与会话里的 bash 共用同一个沙箱 manager；策略明确
        // DangerFullAccess（`sandbox = None`）时显式给无沙箱执行器，避免工具自行读
        // `KIANA_SANDBOX_POLICY` 把会话的 bypass 结论覆盖掉。
        let powershell_operations: Option<Arc<dyn BashOperations>> = if disabled_sandbox {
            Some(Arc::new(DisabledSandboxShellOperations))
        } else {
            sandbox
                .is_none()
                .then(kiana_tools::powershell::create_local_power_shell_operations)
        };
        // 当前 run 的 W3C trace context 注入 bash 子进程（`TRACEPARENT`/`TRACESTATE`）。
        let telemetry_for_bash = Arc::clone(&self.telemetry);
        let trace_context_provider: kiana_tools::bash::TraceContextProvider = Arc::new(move || {
            telemetry_for_bash
                .current_trace_context()
                .map(|trace| (trace.traceparent.to_header(), trace.tracestate))
        });
        let settings = self.settings_manager.get_settings();
        let find_settings = settings
            .tools
            .as_ref()
            .and_then(|tools| tools.find.as_ref());
        let find_sort = match find_settings.and_then(|find| find.sort) {
            Some(FindSortSetting::Path) => FindSortOrder::Path,
            Some(FindSortSetting::Mtime) | None => FindSortOrder::Mtime,
        };
        let find_max_scan_entries = find_settings
            .and_then(|find| find.max_scan_entries)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(DEFAULT_MAX_SCAN_ENTRIES);
        let ls_max_entries = settings
            .tools
            .as_ref()
            .and_then(|tools| tools.ls.as_ref())
            .and_then(|ls| ls.max_entries)
            .and_then(|value| usize::try_from(value).ok());
        let lsp_options = settings
            .raw("tools")
            .as_ref()
            .and_then(LspToolOptions::from_tools_value);
        let path_filter = self.builtin_read_path_filter();
        let diff_presenter: Arc<dyn DiffPresenter> = Arc::new(SessionIdeDiffPresenter {
            core: lock(&self.self_ref).clone(),
        });
        ToolsOptions {
            read: Some(ReadToolOptions {
                auto_resize_images: self.settings_manager.get_image_auto_resize(),
                read_state: Some(Arc::clone(&read_state)),
                ..Default::default()
            }),
            write: Some(WriteToolOptions {
                read_state: Some(Arc::clone(&read_state)),
                execution_policy: Some(Arc::clone(&execution_policy)),
                diff_presenter: Some(Arc::clone(&diff_presenter)),
                ..Default::default()
            }),
            edit: Some(EditToolOptions {
                read_state: Some(Arc::clone(&read_state)),
                execution_policy: Some(Arc::clone(&execution_policy)),
                diff_presenter: Some(diff_presenter),
                ..Default::default()
            }),
            notebook_edit: Some(NotebookEditToolOptions {
                read_state: Some(read_state),
                execution_policy: Some(execution_policy),
            }),
            bash: Some(BashToolOptions {
                operations: bash_operations,
                command_prefix: self.settings_manager.get_shell_command_prefix(),
                shell_path,
                sandbox: sandbox.clone(),
                trace_context: Some(Arc::clone(&trace_context_provider)),
                settings_env: self.effective_env.child_env(),
                timeout_policy: Some(timeout_policy),
                login: shell_settings.login,
                snapshot: shell_snapshot,
                shell_cwd: shell_settings
                    .persist_cwd
                    .then(|| Arc::clone(&self.shell_cwd)),
                workspace_roots: self.bash_cwd_roots(),
                cwd_capture_temp_dir: None,
                shell_cwd_is_scoped: Some(|| kiana_extensions::current_cwd_override().is_some()),
                ..Default::default()
            }),
            powershell: Some(PowerShellToolOptions {
                operations: powershell_operations,
                settings_env: self.effective_env.child_env(),
                sandbox: sandbox.clone(),
                trace_context: Some(trace_context_provider),
                timeout_policy: Some(timeout_policy),
                ..Default::default()
            }),
            grep: Some(GrepToolOptions {
                path_filter: Some(Arc::clone(&path_filter)),
                ..Default::default()
            }),
            find: Some(FindToolOptions {
                path_filter: Some(Arc::clone(&path_filter)),
                sort: find_sort,
                max_scan_entries: find_max_scan_entries,
                ..Default::default()
            }),
            ls: Some(LsToolOptions {
                path_filter: Some(path_filter),
                max_entries: ls_max_entries,
                ..Default::default()
            }),
            lsp: lsp_options,
        }
    }

    /// `tools.apply_patch.models` 配置。
    ///
    /// week 7 handoff 建议在 `kiana-config` 的 settings schema 增加类型化字段；本波
    /// Wire B 的共享文件所有权不包含 `kiana-config`，因此从合并后 `Settings` 的
    /// `tools` 原始值读取（未知键保存在 `extra`，跨层合并按对象递归）。线格式与
    /// `ApplyPatchSettings::from_config` 完全一致（`tools.applyPatch.models` /
    /// `tools.apply_patch.models`）。
    fn apply_patch_settings(&self) -> ApplyPatchSettings {
        self.settings_manager
            .get_settings()
            .raw("tools")
            .map(|tools| ApplyPatchSettings::from_config(&serde_json::json!({ "tools": tools })))
            .unwrap_or_default()
    }

    /// 按当前模型构造内建工具定义。
    ///
    /// 命中 `tools.apply_patch.models` 时，`edit` 槽的模型可见名称为 `apply_patch`。
    /// 会话跟踪工具使用自己的名称，不扩展 `ToolName` 枚举。
    pub(super) fn builtin_tool_definitions(&self) -> IndexMap<String, ToolDefinition> {
        let planning = self.settings_manager.get_planning_settings();
        self.sync_read_only_shell(&planning.read_only_shell);
        let apply_patch_settings = self.apply_patch_settings();
        let model_id = self.current_model().map(|model| model.id);
        let expose_apply_patch =
            should_expose_apply_patch(model_id.as_deref(), &apply_patch_settings);
        let apply_patch_options = ApplyPatchToolOptions {
            read_state: Some(Arc::clone(&self.read_state)),
            execution_policy: Some(self.execution_policy()),
            ..Default::default()
        }
        .with_settings(&apply_patch_settings);
        let definitions = create_all_tool_definitions_for_model(
            self.cwd.clone(),
            Some(self.builtin_tool_options()),
            model_id.as_deref(),
            &apply_patch_settings,
            Some(apply_patch_options),
        );
        // 激活名单/允许列表按实际模型可见名字工作；缓存 `edit` 槽的名字用于双向映射。
        *lock(&self.edit_tool_name) = if expose_apply_patch {
            kiana_tools::index::APPLY_PATCH_TOOL_NAME.to_string()
        } else {
            "edit".to_string()
        };
        let mut definitions: IndexMap<_, _> = definitions
            .into_iter()
            .map(|(name, definition)| (name.as_str().to_string(), definition))
            .collect();
        if self.uses_default_tools
            && self.settings_manager.get_default_tools().is_none()
            && let Some(notebook_edit) = definitions.get("notebook_edit")
        {
            self.queue_default_tool(&notebook_edit.name);
        }
        if let Some(bash) = definitions.get_mut("bash") {
            bash.execute = Arc::new(SessionBashExecute {
                core: lock(&self.self_ref).clone(),
                policy: self.execution_policy(),
                inner: Arc::clone(&bash.execute),
            });
        }
        for mut definition in self
            .plan_session_tool_definitions(&planning)
            .chain(std::iter::once(self.ask_user_tool_definition()))
        {
            if matches!(definition.name.as_str(), "EnterPlanMode" | "ExitPlanMode") {
                // 子代理工具池从父会话的 callable 工具构造，计划开关只供父模型调用。
                definition.exposure = Some(ToolExposure::ModelOnly);
            }
            // 启动时工具表从基础工具名单激活；按计划设置把会话工具加入该名单。
            self.queue_default_tool(&definition.name);
            definitions.insert(definition.name.clone(), definition);
        }
        definitions
    }

    fn is_default_tool_enabled(&self, name: &String) -> bool {
        if !self.uses_default_tools || !self.is_allowed_tool(name) {
            return false;
        }
        let configured = self.settings_manager.get_settings().default_tools;
        let mut active = match configured.as_deref() {
            None => vec![name.clone()],
            Some(entries)
                if !entries.is_empty()
                    && entries
                        .iter()
                        .all(|entry| kiana_config::settings::tools::is_tool_modifier(entry)) =>
            {
                kiana_config::settings::tools::apply_tool_modifiers(
                    std::slice::from_ref(name),
                    entries,
                )
            }
            Some(entries) => {
                if entries.contains(name) {
                    vec![name.clone()]
                } else {
                    Vec::new()
                }
            }
        };
        active = kiana_config::settings::tools::apply_tool_modifiers(
            &active,
            &self.default_tool_modifiers,
        );
        active.contains(name)
    }

    fn queue_default_tool(&self, name: &String) {
        if self.runner().is_none()
            && lock(&self.tool_registry).is_empty()
            && self.is_default_tool_enabled(name)
        {
            lock(&self.pending_tool_names).insert(name.clone());
        }
    }

    /// 同步显式前缀配置；缺省列表由权限分类器提供。
    fn sync_read_only_shell(&self, settings: &ReadOnlyShellSettings) {
        let engine = lock(&self.permissions).clone();
        let Some(engine) = engine else {
            return;
        };
        let resolved = self.settings_manager.resolved();
        let value = resolved.value();
        let mut config = ReadOnlyShellConfig {
            enabled: settings.enabled,
            ..ReadOnlyShellConfig::default()
        };
        if value
            .pointer("/planning/readOnlyShell/allow")
            .is_some_and(JsonValue::is_array)
        {
            config.allow.clone_from(&settings.allow);
        }
        if value
            .pointer("/planning/readOnlyShell/deny")
            .is_some_and(JsonValue::is_array)
        {
            config.deny.clone_from(&settings.deny);
        }
        engine.set_read_only_shell_config(config);
    }

    /// Register the delegation family independently of its initial activation.
    pub(super) fn task_tool_definitions(&self) -> Vec<(String, ToolDefinition)> {
        let Some(delegator) = lock(&self.task_delegator).clone() else {
            return Vec::new();
        };
        let configured = self.settings_manager.get_default_tools();
        create_task_tool_family(delegator)
            .map(|definition| {
                let name = definition.name.clone();
                // The SDK has already applied explicit defaultTools to its initial selection.
                // Keep that selection when the settings layer supplied a list.
                if configured.is_none() {
                    self.queue_default_tool(&name);
                }
                (name, definition)
            })
            .collect()
    }

    /// 用当前选项重建 `base_tool_definitions`。
    ///
    /// 调用方提供了 `base_tools_override` 时不重建（宿主完全接管工具集）。
    pub(super) fn rebuild_builtin_tool_definitions(&self) {
        if self.base_tools_override.is_some() {
            *lock(&self.edit_tool_name) = "edit".to_string();
            return;
        }
        let definitions = self.builtin_tool_definitions();
        {
            let mut base = lock(&self.base_tool_definitions);
            base.clear();
            base.extend(definitions);
            base.extend(self.task_tool_definitions());
        }
        if self.is_agent_run_active.load(Ordering::SeqCst) {
            self.pending_tool_refresh.store(true, Ordering::SeqCst);
        } else {
            self.refresh_tool_registry(None, false);
        }
    }

    /// 配置层整体指纹（`sha256:<hex>`）。
    pub(super) fn config_fingerprint(&self) -> String {
        lock(&self.config_snapshot).fingerprint.clone()
    }

    /// 某个 key path 的配置来源。
    pub(super) fn config_origin(&self, key_path: &str) -> Option<ConfigLayerSource> {
        let snapshot = lock(&self.config_snapshot);
        if let Some(source) = snapshot.origins.get(key_path) {
            return Some(*source);
        }
        let prefix = if key_path.is_empty() {
            String::new()
        } else {
            format!("{key_path}.")
        };
        snapshot
            .origins
            .iter()
            .filter(|(candidate, _)| candidate.starts_with(&prefix))
            .map(|(_, source)| *source)
            .max()
    }

    /// 配置层加载/严格诊断。
    pub(super) fn config_diagnostics(&self) -> Vec<String> {
        let mut diagnostics = lock(&self.config_snapshot).diagnostics.clone();
        diagnostics.extend(
            lock(&self.sandbox_resolution)
                .diagnostics
                .iter()
                .map(|diagnostic| format!("{}: {}", diagnostic.kind.as_str(), diagnostic.message)),
        );
        if self.settings_manager.get_planning_settings().tracking == PlanTracking::TaskTools
            && !lock(&self.tool_definitions).contains_key(TASK_TOOL_NAME)
        {
            diagnostics.push(TASK_TOOLS_UNAVAILABLE.to_string());
        }
        diagnostics
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_config::settings::schema::Settings;

    #[tokio::test]
    async fn shell_definitions_use_session_timeout_settings() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_str().unwrap();
        let settings = SettingsManager::in_memory(Settings {
            extra: IndexMap::from([(
                "shell".to_owned(),
                serde_json::json!({"defaultTimeoutMs": 1_000, "maxTimeoutMs": 1_800_000}),
            )]),
            ..Default::default()
        });
        let local = tokio::task::LocalSet::new();
        let session = local
            .run_until(create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                settings_manager: Some(settings),
                tools: Some(vec!["bash".to_owned(), "powershell".to_owned()]),
                ..Default::default()
            }))
            .await
            .unwrap()
            .session;

        for name in ["bash", "powershell"] {
            let definition = session.get_tool_definition(name).unwrap();
            assert_eq!(
                definition.parameters["properties"]["timeout"]["description"],
                "Timeout in seconds (optional, default 1, maximum 1800)",
                "{name}"
            );
        }
        session.dispose();
    }

    #[tokio::test]
    async fn session_permissions_filter_builtin_discovery_candidates() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        let secrets = workspace.join("secrets");
        let key = secrets.join("key");
        let public = workspace.join("public.txt");
        let outside_env = temp.path().join(".env");
        std::fs::create_dir_all(&secrets).unwrap();
        std::fs::write(&key, "fixture private content").unwrap();
        std::fs::write(&public, "fixture public content").unwrap();
        std::fs::write(&outside_env, "fixture environment content").unwrap();
        let cwd = workspace.to_str().unwrap();
        let settings = SettingsManager::in_memory(Settings {
            extra: IndexMap::from([(
                "permissions".to_owned(),
                serde_json::json!({"deny": ["Read(secrets/**)"]}),
            )]),
            ..Default::default()
        });
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.to_owned()),
                    agent_dir: Some(temp.path().to_string_lossy().into_owned()),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    settings_manager: Some(settings),
                    tools: Some(vec!["grep".to_owned(), "find".to_owned(), "ls".to_owned()]),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                let options = session.core.builtin_tool_options();
                let filters = [
                    options.grep.unwrap().path_filter.unwrap(),
                    options.find.unwrap().path_filter.unwrap(),
                    options.ls.unwrap().path_filter.unwrap(),
                ];
                for filter in &filters {
                    assert!(filter(&workspace));
                    assert!(filter(&public));
                    assert!(!filter(&secrets));
                    assert!(!filter(&key));
                    assert!(!filter(&outside_env));
                }

                let ls = session
                    .core
                    .get_callable_tools()
                    .into_iter()
                    .find(|tool| tool.name == "ls")
                    .unwrap();
                let result = ls
                    .execute
                    .execute(
                        "list-workspace",
                        serde_json::json!({"path": "."}),
                        None,
                        None,
                    )
                    .await
                    .unwrap();
                let [UserContentBlock::Text(text)] = result.content.as_slice() else {
                    panic!("expected one text output");
                };
                assert_eq!(text.text, "public.txt");

                session.set_permission_rules(Vec::new());
                for filter in &filters {
                    assert!(filter(&key));
                    assert!(!filter(&outside_env));
                }
                session.dispose();
            })
            .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bash_snapshot_survives_builtin_tool_rebuild() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_str().unwrap();
        let home = temp.path().join("home");
        let snapshots = temp.path().join("snapshots");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join(".bashrc"), "alias ll='ls -l'\n").unwrap();
        let settings = SettingsManager::in_memory(Settings {
            env: Some(IndexMap::from([
                ("HOME".to_owned(), serde_json::json!(home)),
                ("LC_ALL".to_owned(), serde_json::json!("C")),
            ])),
            extra: IndexMap::from([(
                "shell".to_owned(),
                serde_json::json!({"login": true, "snapshot": {"dir": snapshots}}),
            )]),
            ..Default::default()
        });
        tokio::task::LocalSet::new()
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.to_owned()),
                    agent_dir: Some(cwd.to_owned()),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    settings_manager: Some(settings),
                    tools: Some(vec!["bash".to_owned()]),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;

                session.set_permission_mode(PermissionMode::BypassPermissions);
                let options = session.core.builtin_tool_options().bash.unwrap();
                assert!(options.login);
                assert!(options.operations.is_some());
                let provider = options.snapshot.unwrap();
                assert!(!snapshots.exists());

                let bash = session
                    .core
                    .get_callable_tools()
                    .into_iter()
                    .find(|tool| tool.name == "bash")
                    .unwrap();
                let result = bash
                    .execute
                    .execute(
                        "login-snapshot",
                        serde_json::json!({"command": "shopt -q login_shell && echo LOGIN; type ll"}),
                        None,
                        None,
                    )
                    .await
                    .unwrap();
                let [UserContentBlock::Text(text)] = result.content.as_slice() else {
                    panic!("expected one text output");
                };
                assert!(text.text.contains("LOGIN"));
                assert!(text.text.contains("ll is aliased"));
                assert_eq!(std::fs::read_dir(&snapshots).unwrap().count(), 1);

                session.set_permission_mode(PermissionMode::ReadOnly);
                let options = session.core.builtin_tool_options().bash.unwrap();
                assert!(options.sandbox.is_some());
                assert!(options.operations.is_none());
                assert!(Arc::ptr_eq(&provider, &options.snapshot.unwrap()));
                session.dispose();
            })
            .await;
    }
}
