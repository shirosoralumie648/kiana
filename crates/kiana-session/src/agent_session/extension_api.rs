//! 提供扩展绑定、资源扩展、重载和自动重试设置。
//! 会话前端和启动流程用这些方法安装扩展并更新会话资源。

use super::*;
use kiana_ext_api::events::ResourcesDiscoverReason;
use kiana_resources::loader::ResourceExtensionPaths;
use provider_config::build_extension_resource_paths;

impl AgentSession {
    /// Keep the live tool catalog and paused MCP connections intact while
    /// replacing skill commands and the model-facing skill list.
    pub async fn refresh_skills(&self) -> Result<(), String> {
        self.loader()
            .refresh_skills()
            .await
            .map_err(|e| e.to_string())?;
        // Registration depends on the refreshed definitions. Reuse the live
        // extension runner so refreshing skills never reconnects paused MCP servers.
        let skills = self.loader().get_skills().skills;
        self.core.sync_skill_definitions(&skills, false);
        let mut revoked = false;
        if let Some(tool) = lock(&self.core.skill_tool).clone() {
            // An activation belongs to its original file. A same-named
            // replacement must not inherit its permissions, hooks or model.
            let retained: HashSet<_> = skills
                .iter()
                .map(|skill| (skill.name.as_str(), skill.file_path.as_str()))
                .collect();
            for previous in tool.definitions() {
                if !retained.contains(&(previous.name(), previous.file_path())) {
                    revoked |= tool.deactivate(previous.name());
                }
            }
            if skills.is_empty() {
                // The registry skips empty skill tools, but host activation
                // still has access to the shared handle.
                tool.update_definitions(Vec::new());
            }
        }
        self.core.refresh_tool_registry(None, false);
        if revoked {
            self.core.sync_skill_runtime();
        }
        Ok(())
    }

    // -- 扩展绑定 -----------------------------------------------------------

    /// 执行 `SessionStart` hooks（best-effort）。`additionalContext` 暂存到下一次
    /// provider 请求的 hidden context；其他输出经 `hook_notification` 呈现。
    #[doc(hidden)]
    pub async fn run_session_start_hook(&self, source: &str) {
        self.core.run_session_start_hook(source).await;
    }

    /// 执行 `SessionEnd` hooks（best-effort，忽略决策）。
    #[doc(hidden)]
    pub async fn run_session_end_hook(&self, reason: &str) {
        self.core.run_session_end_hook(reason).await;
    }

    /// 最近的 hook 审计记录（有界环形缓冲，最旧的在前）。
    pub fn hook_audit_records(&self) -> Vec<HookAuditRecord> {
        self.core.hook_audit_records()
    }

    /// Install the host UI before dispatching extension calls for this session.
    pub fn set_extension_ui(&self, ui: Arc<dyn ExtensionUiContext>, mode: ExtensionMode) {
        *lock(&self.core.extension_ui_context) = Some(Arc::clone(&ui));
        *lock(&self.core.extension_mode) = mode;
        if let Some(runner) = self.core.runner() {
            runner.set_ui_context(Some(ui), mode);
        }
    }

    /// `bindExtensions(bindings)`。
    pub async fn bind_extensions(&self, bindings: ExtensionBindings) {
        if let Some(ui) = bindings.ui_context {
            *lock(&self.core.extension_ui_context) = Some(ui);
        }
        if let Some(mode) = bindings.mode {
            *lock(&self.core.extension_mode) = mode;
        }
        if let Some(actions) = bindings.command_context_actions {
            *lock(&self.core.extension_command_context_actions) = Some(actions);
        }
        if let Some(handler) = bindings.abort_handler {
            *lock(&self.core.extension_abort_handler) = Some(handler);
        }
        if let Some(handler) = bindings.shutdown_handler {
            *lock(&self.core.extension_shutdown_handler) = Some(handler);
        }
        if let Some(listener) = bindings.on_error {
            *lock(&self.core.extension_error_listener) = Some(listener);
        }
        if let Some(runner) = self.core.runner() {
            self.apply_extension_bindings(&runner);
            let _ = runner
                .emit(ExtensionEvent::Session(SessionEvent::Start(
                    self.core.session_start_event.clone(),
                )))
                .await;
            runner.report_unhandled_mcp_servers();
        }
        let hook_source = match self.core.session_start_event.reason {
            kiana_ext_api::events::SessionStartReason::Startup => "startup",
            kiana_ext_api::events::SessionStartReason::Reload => "reload",
            kiana_ext_api::events::SessionStartReason::New => "new",
            kiana_ext_api::events::SessionStartReason::Resume => "resume",
            kiana_ext_api::events::SessionStartReason::Fork => "fork",
        };
        self.core.run_session_start_hook(hook_source).await;
        let reason = match self.core.session_start_event.reason {
            kiana_ext_api::events::SessionStartReason::Reload => ResourcesDiscoverReason::Reload,
            _ => ResourcesDiscoverReason::Startup,
        };
        self.extend_resources_from_extensions(reason).await;
    }

    async fn extend_resources_from_extensions(&self, reason: ResourcesDiscoverReason) {
        let Some(runner) = self.core.runner() else {
            return;
        };
        if !runner.has_handlers("resources_discover") {
            return;
        }
        let paths = match runner.emit_resources_discover(&self.core.cwd, reason).await {
            Ok(paths) => paths,
            Err(_) => return,
        };
        if paths.skill_paths.is_empty()
            && paths.prompt_paths.is_empty()
            && paths.theme_paths.is_empty()
        {
            return;
        }
        let extension_paths = ResourceExtensionPaths {
            skill_paths: build_extension_resource_paths(&paths.skill_paths),
            prompt_paths: build_extension_resource_paths(&paths.prompt_paths),
            theme_paths: build_extension_resource_paths(&paths.theme_paths),
        };
        if self.loader().extend_resources(extension_paths).is_ok() {
            self.refresh_command_sources();
            let names = self.core.get_active_tool_names();
            let _ = self.core.rebuild_system_prompt(&names);
        }
    }

    /// `reload(options?)`：刷新记忆快照并重建扩展运行时。向旧 runner 发 `session_shutdown` 并
    /// 失效 → 记录默认工具集（重载前后对比用于补激活）→ 重载设置与 API provider 注册
    /// 表、重载资源加载器 → 以「旧激活工具 + 新增默认工具 + 旧 flag 值」重建运行时 →
    /// 有绑定时回调 `before_session_start` 并重发 `session_start`（reason = reload）与
    /// `resources_discover`。
    pub async fn reload(
        &self,
        before_session_start: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<(), AgentSessionError> {
        self.core.ensure_prompt_snapshot_loaded();
        let _ = self.refresh_memory();
        let Some(old_runner) = self.core.runner() else {
            return Ok(());
        };
        let previous_flag_values = old_runner.get_flag_values();
        kiana_extensions::runner::emit_session_shutdown_event(
            &old_runner,
            kiana_ext_api::events::SessionShutdownEvent {
                event_type: kiana_ext_api::events::SessionShutdownEventType::SessionShutdown,
                reason: kiana_ext_api::events::SessionShutdownReason::Reload,
                target_session_file: None,
            },
        )
        .await;
        old_runner.invalidate(None);
        let uses_default = self.core.uses_default_tools;
        let modifiers = self.core.default_tool_modifiers.clone();
        let get_default_tools = |core: &Core| -> Vec<String> {
            if uses_default {
                let base = core
                    .settings_manager
                    .get_default_tools()
                    .unwrap_or_else(|| {
                        kiana_config::settings::tools::DEFAULT_TOOL_NAMES
                            .iter()
                            .map(|name| name.to_string())
                            .collect()
                    });
                kiana_config::settings::tools::apply_tool_modifiers(&base, &modifiers)
            } else {
                Vec::new()
            }
        };
        let previous_default_tools: HashSet<String> =
            get_default_tools(&self.core).into_iter().collect();
        self.core.settings_manager.reload().await;
        self.core.sync_queue_modes_from_settings();
        kiana_ai::compat::reset_api_providers();
        let loader = self.loader();
        if loader.reload(None).await.is_ok() {
            let instructions = loader.get_instructions();
            self.core.reset_instruction_state(&instructions);
            self.core.reset_rule_state(&instructions);
        }
        let added_default_tools: Vec<String> = get_default_tools(&self.core)
            .into_iter()
            .filter(|name| !previous_default_tools.contains(name))
            .collect();
        {
            let active = self.core.get_active_tool_names();
            let mut pending = lock(&self.core.pending_tool_names);
            for name in active {
                pending.insert(name);
            }
        }
        self.refresh_command_sources();
        let mut active = self.core.get_active_tool_names();
        active.extend(added_default_tools);
        self.build_runtime(Some(active), Some(previous_flag_values), true);
        let has_bindings = lock(&self.core.extension_ui_context).is_some()
            || lock(&self.core.extension_command_context_actions).is_some()
            || lock(&self.core.extension_shutdown_handler).is_some()
            || lock(&self.core.extension_error_listener).is_some();
        if has_bindings {
            if let Some(callback) = before_session_start {
                callback();
            }
            if let Some(runner) = self.core.runner() {
                let _ = runner
                    .emit(ExtensionEvent::Session(SessionEvent::Start(
                        SessionStartEvent {
                            event_type: kiana_ext_api::events::SessionStartEventType::SessionStart,
                            reason: kiana_ext_api::events::SessionStartReason::Reload,
                            previous_session_file: None,
                        },
                    )))
                    .await;
                runner.report_unhandled_mcp_servers();
            }
            self.extend_resources_from_extensions(ResourcesDiscoverReason::Reload)
                .await;
        }
        Ok(())
    }

    // -- 自动重试 -----------------------------------------------------------

    /// `abortRetry()`。
    pub fn abort_retry(&self) {
        self.core.abort_retry();
    }

    /// `get isRetrying()`。
    pub fn is_retrying(&self) -> bool {
        self.core.is_retrying()
    }

    /// `get autoRetryEnabled()`。
    pub fn auto_retry_enabled(&self) -> bool {
        self.core.settings_manager.get_retry_enabled()
    }

    /// `setAutoRetryEnabled(enabled)`。
    pub fn set_auto_retry_enabled(&self, enabled: bool) {
        let _ = self.core.settings_manager.set_retry_enabled(enabled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_config::settings::schema::Settings;
    use kiana_memory::{
        MemoryConfig, MemoryEntryDraft, MemoryService, MemoryStore, MemoryType, ScopePaths,
        WriteBatch, WriteSource,
    };

    #[tokio::test]
    async fn reload_refreshes_memory_without_a_runner() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        let paths = ScopePaths::legacy_project_at(dir.path());
        let mut settings = Settings::default();
        settings.extra.insert(
            "memory".into(),
            serde_json::json!({
                "enabled": true,
                "root": paths.root.to_str().unwrap(),
                "scopes": {"user": false}
            }),
        );
        tokio::task::LocalSet::new()
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.to_owned()),
                    agent_dir: Some(cwd.to_owned()),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    settings_manager: Some(SettingsManager::in_memory(settings)),
                    no_tools: Some(NoTools::All),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                let runner = lock(&session.core.extension_runner).take().unwrap();
                assert!(session.memory_enabled());
                assert!(session.memory_prompt_index().is_none());

                let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
                MemoryService::trusted(store)
                    .apply(
                        WriteBatch::new().add(MemoryEntryDraft::new(
                            "deploy-rule2",
                            "Deploy guidance",
                            MemoryType::User,
                            "Deploy on Mondays.",
                        )),
                        WriteSource::User,
                    )
                    .unwrap();

                session.reload(None).await.unwrap();

                assert!(session.core.runner().is_none());
                assert!(
                    session
                        .memory_prompt_index()
                        .unwrap()
                        .contains("deploy-rule2")
                );
                *lock(&session.core.extension_runner) = Some(runner);
                session.dispose();
            })
            .await;
    }
}
