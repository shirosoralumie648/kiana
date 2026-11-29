//! 构造 AgentSession，并装配运行时、扩展核心和工具状态。
//! 会话构造入口与扩展绑定、重载流程使用这里的装配方法。

use super::*;
use crate::subagent::task_tool::{TASK_TOOL_FAMILY, TASK_TOOL_NAME, is_delegation_tool_name};
use kiana_config::settings::ConfigLayersError;
use kiana_core::slash_commands::{SlashCommandInfo, SlashCommandSource};
use kiana_tools::definition::create_tool_definition_from_agent_tool;
use nested_host::{
    ExecuteToolAction, GetCallableToolsAction, GetSystemPromptOptionsAction,
    RegisterNativeProviderAction,
};
use provider_config::provider_config_to_input;
use session_thread::{bridge_local, register_loader, unregister_loader};
use tool_bridge::SessionTaskDelegator;

impl AgentSession {
    /// `new AgentSession(config)`。
    ///
    /// # Panics
    ///
    /// 管理员策略使用更高版本的设置格式或结构化输出 schema 无效时终止构造。
    pub fn new(config: AgentSessionConfig) -> Self {
        if let Some(schema) = &config.structured_output_schema {
            validate_structured_output_schema(schema).unwrap_or_else(|error| panic!("{error}"));
        }
        Self::new_with_env(config, None, false).unwrap_or_else(|error| panic!("{error}"))
    }

    pub(crate) fn new_with_env(
        mut config: AgentSessionConfig,
        effective_env: Option<Arc<EffectiveEnv>>,
        warn_prebuilt_runtime: bool,
    ) -> Result<Self, ConfigLayersError> {
        // 在宿主线程的 `LocalSet` 上下文里安装扩展派发桥（ARCHITECTURE §4.2）。构造期
        // 安装失败（调用方没有 `LocalSet`）时桥退化为同步轮询。
        let _ = bridge_local();
        if let Some(excluded) = &mut config.excluded_tool_names
            && helpers::create_owned_tool_matcher(excluded.clone())(TASK_TOOL_NAME)
        {
            excluded.extend(TASK_TOOL_FAMILY[1..].iter().map(ToString::to_string));
        }
        let resource_loader = Arc::clone(&config.resource_loader);
        let resource_loader_id = register_loader(&resource_loader);
        let core = match Core::new(
            config,
            resource_loader_id,
            effective_env,
            warn_prebuilt_runtime,
        ) {
            Ok(core) => Arc::new(core),
            Err(error) => {
                unregister_loader(resource_loader_id);
                return Err(error);
            }
        };
        core.install_structured_output_finish_turn();
        core.install_agent_hooks();
        core.bind_prompt_executor();
        core.initialize_memory_runtime();
        // 子代理工作区回收统一延迟到 `recover_work` 之后由 sdk 带着完整 keep-set
        // 扫描（`AgentSession::sweep_subagent_workspaces`）。没有 Work 账本时不能用
        // 空 keep-set 扫描共享目录：别的会话里崩溃遗留的可恢复 worktree 会被误删。
        // 恢复的 canonical 修复（InterruptedTurn 的合成结果）写进了 session manager；
        // Agent 的历史是构造前由 SDK 从旧投影装入的，这里重建一次消息视图。其余分类
        // 只修请求视图（孤儿 tool result 从本次请求移除，但会话文件保留）。
        if core.recovery_needs_refresh() {
            core.refresh_finalized_context_with_recovery();
        }
        let session = AgentSession {
            core: Arc::clone(&core),
            resource_loader_id,
        };
        // task 工具的执行桥：持有 Core 的 Weak，避免 Core → delegator → AgentSession
        // 的循环引用；真正的执行在 `run_on_session_thread` 上驱动。
        *lock(&core.task_delegator) = Some(Arc::new(SessionTaskDelegator {
            core: Arc::downgrade(&core),
            resource_loader_id,
            events: Arc::default(),
        }));
        if let Some(warmer) = &core.cache_warmer {
            let weak = Arc::downgrade(&core);
            warmer.set_on_warmed(Some(Arc::new(move |entry| {
                if let Some(core) = weak.upgrade() {
                    core.emit(AgentSessionEvent::EntryAppended {
                        entry: SessionEntry::Usage(entry),
                    });
                }
            })));
        }
        session.refresh_command_sources();
        session.build_runtime(core.initial_active_tool_names.clone(), None, true);
        if core.uses_default_tools {
            session.restore_tools_from_transcript(&core.default_tool_modifiers);
        }
        core.start_config_watch();
        Ok(session)
    }

    pub(super) fn loader(&self) -> Arc<dyn ResourceLoader> {
        lookup_loader(self.resource_loader_id).expect("resource loader is registered")
    }

    /// 采集资源加载器里扩展命令/prompt/技能所需的数据（转调 [`Core`]）。
    pub(super) fn refresh_command_sources(&self) {
        self.core.refresh_command_sources_from_loader();
    }

    /// `_buildRuntime`：组装一轮扩展运行时 —— 重建内建（或 override）工具定义，用快照
    /// 创建 [`ExtensionRunner`]，应用绑定时已保存的 UI 上下文/模式/错误监听，绑定会话
    /// 动作，最后以初始激活名单刷新工具注册表。`reload` 也会走这里（复用旧 flag 值）。
    pub(super) fn build_runtime(
        &self,
        active_tool_names: Option<Vec<String>>,
        flag_values: Option<IndexMap<String, kiana_ext_api::types::FlagValue>>,
        include_all_extension_tools: bool,
    ) {
        // 资源 reload 后强制重新读取技能正文（`refresh_command_sources` 的按需缓存
        // 只比较路径/名字，正文变更需要显式刷新）。
        self.core
            .sync_skill_definitions(&self.loader().get_skills().skills, true);
        let base_tool_definitions: Vec<(String, ToolDefinition)> =
            match &self.core.base_tools_override {
                Some(overrides) => overrides
                    .iter()
                    .map(|(name, tool)| {
                        (
                            name.clone(),
                            create_tool_definition_from_agent_tool(tool.clone()),
                        )
                    })
                    .collect(),
                // 会话级读记录表与执行策略在这里注入：read/write/edit 共用同一份
                // `ReadStateRegistry`，write/edit/bash 共用同一份 `ExecutionPolicy`；
                // 权限模式/addDirs 变化后由 `Core::rebuild_builtin_tool_definitions`
                // 走同一条构造路径。
                None => {
                    let mut definitions: Vec<(String, ToolDefinition)> = self
                        .core
                        .builtin_tool_definitions()
                        .into_iter()
                        .map(|(name, definition)| (name.as_str().to_string(), definition))
                        .collect();
                    definitions.extend(self.core.task_tool_definitions());
                    definitions
                }
            };
        {
            let mut definitions = lock(&self.core.base_tool_definitions);
            definitions.clear();
            for (name, definition) in base_tool_definitions {
                definitions.insert(name, definition);
            }
        }

        let extensions = self.loader().get_extensions();
        let model_registry = Arc::new(ModelRegistry::new(Arc::new(
            self.core.model_runtime.clone(),
        )));
        let runner = Arc::new(ExtensionRunner::new(
            extensions.extensions,
            extensions.runtime,
            std::path::PathBuf::from(&self.core.cwd),
            self.core.snapshot.clone(),
            model_registry,
        ));
        if let Some(flag_values) = flag_values {
            for (name, value) in flag_values {
                runner.set_flag_value(&name, value);
            }
        }
        *lock(&self.core.extension_runner) = Some(Arc::clone(&runner));
        if let Some(runner_ref) = &self.core.extension_runner_ref {
            *lock(runner_ref) = Some(Arc::clone(&runner));
        }
        self.core.refresh_runner_shell_cwd();
        // 扩展直接执行工具（`ctx.tools[i].execute` / `create*Tool().execute`）绕过
        // `before_tool_call`；把权限检查装到扩展 JS 所在的线程上。闭包只持有 `Weak`，
        // 会话销毁后自然失效（此时扩展也不应再执行）。
        let permission_core = Arc::downgrade(&self.core);
        kiana_extensions::runner::set_tool_permission_check(Some(Rc::new(move |name, args| {
            let core = permission_core.clone();
            Box::pin(async move {
                match core.upgrade() {
                    Some(core) => core.tool_permission_refusal(name, args).await,
                    None => Some("permission context is no longer available".to_string()),
                }
            })
        })));
        self.bind_extension_core(&runner);
        self.apply_extension_bindings(&runner);

        let default_active_tool_names: Vec<String> = match &self.core.base_tools_override {
            Some(overrides) => overrides.keys().cloned().collect(),
            None => kiana_config::settings::tools::DEFAULT_TOOL_NAMES
                .iter()
                .map(|name| name.to_string())
                .collect(),
        };
        let base_active = active_tool_names.unwrap_or(default_active_tool_names);
        self.core
            .refresh_tool_registry(Some(base_active), include_all_extension_tools);
    }

    pub(super) fn apply_extension_bindings(&self, runner: &Arc<ExtensionRunner>) {
        runner.set_ui_context(
            lock(&self.core.extension_ui_context).clone(),
            *lock(&self.core.extension_mode),
        );
        runner.bind_command_context(lock(&self.core.extension_command_context_actions).clone());
        if let Some(unsubscribe) = lock(&self.core.extension_error_unsubscriber).take() {
            unsubscribe();
        }
        if let Some(listener) = lock(&self.core.extension_error_listener).clone() {
            let unsubscribe = runner.on_error(listener);
            *lock(&self.core.extension_error_unsubscriber) = Some(unsubscribe);
        }
    }

    /// `_bindExtensionCore`：把会话的各个动作（`ExtensionActions` /
    /// `ExtensionContextActions` / `ProviderActions`）绑定到 runner。所有动作闭包只捕获
    /// 注册 id，运行时经 `lookup_core` 升级；会话已释放时静默返回缺省值。与 TS 的语义
    /// 差异点都以行内注释标出（错误通道缺失的动作记录到 `persistence_error`，注册
    /// provider 失败用 panic 复刻同步抛出）。
    fn bind_extension_core(&self, runner: &Arc<ExtensionRunner>) {
        let session_id = self.core.registry_id.load(Ordering::SeqCst) as usize;

        // -- ExtensionActions --
        let send_id = session_id;
        let send_message: kiana_ext_api::types::SendMessageHandler = Arc::new(move |options| {
            let Some(core) = lookup_core(send_id) else {
                return;
            };
            let message = CustomMessage {
                role: kiana_session_core::messages::CustomRole::Custom,
                custom_type: options.message.custom_type,
                content: serde_json::to_value(&options.message.content)
                    .unwrap_or(serde_json::Value::Null),
                display: options.message.display,
                details: options.message.details,
                timestamp: now_ms() as f64,
            };
            // TS: `this.sendCustomMessage(...).catch(err => runner.emitError(...))`：不阻塞
            // 调用方，但失败必须走扩展错误通道。
            let error_runner = core.runner();
            spawn_local_dispatch(async move {
                if let Err(error) = core
                    .send_custom_message(message, options.trigger_turn, options.deliver_as)
                    .await
                    && let Some(runner) = error_runner
                {
                    runner.emit_error(ExtensionError {
                        extension_path: "<runtime>".to_string(),
                        event: "send_message".to_string(),
                        error: error.to_string(),
                        stack: None,
                    });
                }
            });
        });
        let send_user_id = session_id;
        let send_user_message: kiana_ext_api::types::SendUserMessageHandler =
            Arc::new(move |content, options| {
                let Some(core) = lookup_core(send_user_id) else {
                    return;
                };
                let error_runner = core.runner();
                spawn_local_dispatch(async move {
                    if let Err(error) = core.send_user_message(content, options).await
                        && let Some(runner) = error_runner
                    {
                        runner.emit_error(ExtensionError {
                            extension_path: "<runtime>".to_string(),
                            event: "send_user_message".to_string(),
                            error: error.to_string(),
                            stack: None,
                        });
                    }
                });
            });
        let append_id = session_id;
        let append_entry: kiana_ext_api::types::AppendEntryHandler =
            Arc::new(move |custom_type, data| {
                let Some(core) = lookup_core(append_id) else {
                    return;
                };
                // plan-mode 扩展通过自定义条目持久化状态；同步进会话级 plan 状态，
                // pruning 保护与压缩恢复都读取它。
                core.observe_plan_custom_entry(&custom_type, data.as_ref());
                let entry_id = core
                    .with_session_mut(|manager| manager.append_custom_entry(&custom_type, data));
                match entry_id {
                    Ok(entry_id) => {
                        if let Some(entry) =
                            core.with_session(|manager| manager.get_entry(&entry_id).cloned())
                        {
                            core.emit(AgentSessionEvent::EntryAppended { entry });
                        }
                    }
                    // TS 的 `appendEntry` 同步抛出到扩展；动作签名返回 ()（冻结契约），
                    // 记录后由下一次 run 结束点暴露。
                    Err(error) => core.record_persistence_error(error),
                }
            });
        let name_id = session_id;
        let set_session_name: kiana_ext_api::types::SetSessionNameHandler = Arc::new(move |name| {
            if let Some(core) = lookup_core(name_id) {
                core.set_session_name_inner(&name);
            }
        });
        let get_name_id = session_id;
        let get_session_name: kiana_ext_api::types::GetSessionNameHandler =
            Arc::new(move || lookup_core(get_name_id).and_then(|core| core.session_name()));
        let label_id = session_id;
        let set_label: kiana_ext_api::types::SetLabelHandler = Arc::new(move |entry_id, label| {
            let Some(core) = lookup_core(label_id) else {
                return;
            };
            if let Err(error) = core.with_session_mut(|manager| {
                manager.append_label_change(&entry_id, label.as_deref())
            }) {
                core.record_persistence_error(error);
            }
        });
        let tools_id = session_id;
        let get_active_tools: kiana_ext_api::types::GetActiveToolsHandler = Arc::new(move || {
            lookup_core(tools_id)
                .map(|core| core.get_active_tool_names())
                .unwrap_or_default()
        });
        let all_tools_id = session_id;
        let get_all_tools: kiana_ext_api::types::GetAllToolsHandler = Arc::new(move || {
            lookup_core(all_tools_id)
                .map(|core| core.get_all_tools())
                .unwrap_or_default()
        });
        let settings_id = session_id;
        let get_settings: kiana_ext_api::types::GetSettingsHandler = Arc::new(move || {
            lookup_core(settings_id)
                .map(|core| core.settings_manager.get_settings())
                .unwrap_or_default()
        });
        let set_active_id = session_id;
        let set_active_tools: kiana_ext_api::types::SetActiveToolsHandler =
            Arc::new(move |names| {
                if let Some(core) = lookup_core(set_active_id) {
                    core.set_active_tools_by_name(&names);
                }
            });
        let refresh_id = session_id;
        let refresh_tools: kiana_ext_api::types::RefreshToolsHandler = Arc::new(move || {
            if let Some(core) = lookup_core(refresh_id) {
                core.pending_tool_refresh.store(true, Ordering::SeqCst);
            }
        });
        let commands_id = session_id;
        let runner_commands = Arc::clone(runner);
        let get_commands: kiana_ext_api::types::GetCommandsHandler = Arc::new(move || {
            let Some(core) = lookup_core(commands_id) else {
                return Vec::new();
            };
            let mut commands: Vec<SlashCommandInfo> = runner_commands
                .get_registered_commands()
                .into_iter()
                .map(|command| SlashCommandInfo {
                    name: command.invocation_name,
                    description: command.description,
                    source: SlashCommandSource::Extension,
                    source_info: command.source_info,
                })
                .collect();
            for template in core.prompt_templates_snapshot() {
                commands.push(SlashCommandInfo {
                    name: template.name,
                    description: Some(template.description),
                    source: SlashCommandSource::Prompt,
                    source_info: template.source_info,
                });
            }
            // TS 的 `getCommands` 每次读 live loader 的技能列表。
            core.refresh_command_sources_from_loader();
            for skill in lock(&core.commands).skills.iter() {
                commands.push(SlashCommandInfo {
                    name: format!("skill:{}", skill.name),
                    description: Some(skill.description.clone()),
                    source: SlashCommandSource::Skill,
                    source_info: skill.source_info.clone(),
                });
            }
            commands
        });
        let set_model_id = session_id;
        let set_model: kiana_ext_api::types::SetModelHandler = Arc::new(move |model| {
            let core = lookup_core(set_model_id);
            Box::pin(async move {
                let Some(core) = core else {
                    return false;
                };
                if !core.model_runtime.has_configured_auth(&model.provider) {
                    return false;
                }
                core.set_model_impl(model, None, ModelMutationOptions::default())
                    .await
                    .is_ok()
            })
        });
        let get_thinking_id = session_id;
        let get_thinking_level: kiana_ext_api::types::GetThinkingLevelHandler =
            Arc::new(move || {
                lookup_core(get_thinking_id)
                    .map(|core| core.agent.thinking_level())
                    .unwrap_or(ModelThinkingLevel::Off)
            });
        let set_thinking_id = session_id;
        let set_thinking_level: kiana_ext_api::types::SetThinkingLevelHandler =
            Arc::new(move |level| {
                if let Some(core) = lookup_core(set_thinking_id) {
                    // TS 的 setThinkingLevel 在 appendThinkingLevelChange 失败时同步抛出；
                    // `kiana-ext-api` 的这个动作签名没有错误通道（冻结契约），因此只能忽略。
                    let _ = core.set_thinking_level_impl(level, ModelMutationOptions::default());
                }
            });

        let actions = kiana_ext_api::types::ExtensionActions {
            send_message,
            send_user_message,
            append_entry,
            set_session_name,
            get_session_name,
            set_label,
            get_active_tools,
            get_all_tools,
            get_settings,
            set_active_tools,
            refresh_tools,
            get_commands,
            set_model,
            get_thinking_level,
            set_thinking_level,
        };

        // -- ExtensionContextActions --
        let get_model_id = session_id;
        let context_get_model: Arc<dyn Fn() -> Option<Model> + Send + Sync> =
            Arc::new(move || lookup_core(get_model_id).and_then(|core| core.current_model()));
        let scoped_id = session_id;
        let get_scoped_models: Arc<
            dyn Fn() -> Vec<kiana_config::models::resolver::ScopedModel> + Send + Sync,
        > = Arc::new(move || {
            lookup_core(scoped_id)
                .map(|core| {
                    lock(&core.scoped_models)
                        .iter()
                        .map(|entry| kiana_config::models::resolver::ScopedModel {
                            model: entry.model.clone(),
                            thinking_level: entry.thinking_level,
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        let idle_id = session_id;
        let is_idle: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            lookup_core(idle_id)
                .map(|core| core.is_idle())
                .unwrap_or(true)
        });
        let trust_id = session_id;
        let is_project_trusted: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            lookup_core(trust_id)
                .map(|core| core.settings_manager.is_project_trusted())
                .unwrap_or(false)
        });
        let signal_id = session_id;
        let get_signal: Arc<dyn Fn() -> Option<CancellationToken> + Send + Sync> =
            Arc::new(move || lookup_core(signal_id).and_then(|core| core.agent.signal()));
        let abort_id = session_id;
        let abort: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let Some(core) = lookup_core(abort_id) else {
                return;
            };
            // TS：绑定 abortHandler 时由它接管（交互模式会先恢复队列到编辑器）；否则 abort()。
            if let Some(handler) = lock(&core.extension_abort_handler).clone() {
                handler();
                return;
            }
            core.request_abort();
        });
        let pending_id = session_id;
        let has_pending_messages: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            lookup_core(pending_id)
                .map(|core| core.agent.tracked_message_count() > 0)
                .unwrap_or(false)
        });
        let shutdown_id = session_id;
        let shutdown: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(core) = lookup_core(shutdown_id)
                && let Some(handler) = lock(&core.extension_shutdown_handler).clone()
            {
                handler();
            }
        });
        let usage_id = session_id;
        let get_context_usage: Arc<
            dyn Fn() -> Option<kiana_ext_api::types::ContextUsage> + Send + Sync,
        > = Arc::new(move || lookup_core(usage_id).and_then(|core| core.get_context_usage_inner()));
        let compact_id = session_id;
        let compact: Arc<dyn Fn(Option<CompactOptions>) + Send + Sync> = Arc::new(move |options| {
            let Some(core) = lookup_core(compact_id) else {
                return;
            };
            let options = options.unwrap_or_default();
            // TS: `void this.compact(...).then(onComplete, onError)`。派发到常驻派发表，
            // 这样即使调用点在另一次扩展派发内部也不会被丢弃。
            spawn_local_dispatch(async move {
                match core.compact(options.custom_instructions, None).await {
                    Ok(result) => {
                        if let Some(on_complete) = options.on_complete {
                            on_complete(result);
                        }
                    }
                    Err(error) => {
                        if let Some(on_error) = options.on_error {
                            on_error(Box::new(error));
                        }
                    }
                }
            });
        });
        let prompt_id = session_id;
        let get_system_prompt: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(move || {
            lookup_core(prompt_id)
                .map(|core| core.system_prompt_inner())
                .unwrap_or_default()
        });
        let system_options_id = session_id;
        let get_system_prompt_options: Option<GetSystemPromptOptionsAction> =
            Some(Arc::new(move || {
                // TS: `getSystemPromptOptions: () => this._baseSystemPromptOptions` —— 始终是
                // 会话的基础选项对象，即使当前有 run 进行中（不使用 `_runSystemPromptOptions`）。
                lookup_core(system_options_id)
                    .and_then(|core| lock(&core.base_system_prompt_options).clone())
                    .map(|options| normalized_to_build_options(&options))
                    .unwrap_or_else(|| BuildSystemPromptOptions {
                        cwd: lookup_core(system_options_id)
                            .map(|core| core.cwd.clone())
                            .unwrap_or_default(),
                        ..Default::default()
                    })
            }));
        let execute_id = session_id;
        let execute_tool: Option<ExecuteToolAction> =
            Some(Arc::new(move |caller_id, name, args, options| {
                // SEC-01-06：dispatch_local 会 spawn_local，任务局部作用域不会自动
                // 传播；在派生点捕获并在子任务里恢复，嵌套执行仍使用发起者作用域。
                let nested_scope = kiana_extensions::runner::current_nested_tool_scope();
                Box::pin(async move {
                    dispatch_local(kiana_extensions::with_optional_nested_tool_scope(
                        nested_scope,
                        async move {
                            match lookup_core(execute_id) {
                                Some(core) => {
                                    core.execute_nested_tool_call(caller_id, name, args, options)
                                        .await
                                }
                                None => AgentToolCallOutcome {
                                    tool_call: AgentToolCall {
                                        kind_tool_call: kiana_ai::types::ToolCallKind::ToolCall,
                                        id: caller_id,
                                        name,
                                        arguments: Default::default(),
                                        thought_signature: None,
                                        namespace: None,
                                        arguments_error: None,
                                    },
                                    result: kiana_agent_core::AgentToolResult {
                                        content: vec![text_content("Session is disposed")],
                                        details: serde_json::Value::Null,
                                        structured_content: None,
                                        usage: None,
                                        is_error: None,
                                        terminate: None,
                                    },
                                    is_error: true,
                                    duration_ms: None,
                                },
                            }
                        },
                    ))
                    .await
                    .unwrap_or_else(|| AgentToolCallOutcome {
                        tool_call: AgentToolCall {
                            kind_tool_call: kiana_ai::types::ToolCallKind::ToolCall,
                            id: String::new(),
                            name: String::new(),
                            arguments: Default::default(),
                            thought_signature: None,
                            namespace: None,
                            arguments_error: None,
                        },
                        result: kiana_agent_core::AgentToolResult {
                            content: vec![text_content("Session is disposed")],
                            details: serde_json::Value::Null,
                            structured_content: None,
                            usage: None,
                            is_error: None,
                            terminate: None,
                        },
                        is_error: true,
                        duration_ms: None,
                    })
                })
            }));
        let callable_id = session_id;
        let get_callable_tools: Option<GetCallableToolsAction> = Some(Arc::new(move || {
            lookup_core(callable_id)
                .map(|core| core.get_callable_tools())
                .unwrap_or_default()
        }));

        let context_actions = kiana_ext_api::types::ExtensionContextActions {
            get_model: context_get_model,
            get_scoped_models,
            is_idle,
            is_project_trusted,
            get_signal,
            abort,
            has_pending_messages,
            shutdown,
            get_context_usage,
            compact,
            get_system_prompt,
            get_system_prompt_options,
            execute_tool,
            get_callable_tools,
        };

        // -- ProviderActions --
        let register_id = session_id;
        let register_provider: Option<
            Arc<dyn Fn(String, kiana_ext_api::types::ProviderConfig) + Send + Sync>,
        > = Some(Arc::new(move |name, config| {
            if let Some(core) = lookup_core(register_id) {
                match core
                    .model_runtime
                    .register_provider(&name, provider_config_to_input(config))
                {
                    Ok(()) => core.refresh_current_model_from_registry(),
                    // TS: `this._modelRuntime.registerProvider(...)` 同步抛出到扩展的
                    // `kiana.registerProvider(...)` 调用点。注入的 Rust 闭包用 panic 形态
                    // “抛出”，由 kiana-extensions runner 的 `catch_item` 转成 JS 异常。
                    Err(error) => throw_provider_error(error),
                }
            }
        }));
        let register_native_id = session_id;
        let register_native_provider: Option<RegisterNativeProviderAction> =
            Some(Arc::new(move |provider| {
                if let Some(core) = lookup_core(register_native_id) {
                    match core.model_runtime.register_native_provider(provider) {
                        Ok(()) => core.refresh_current_model_from_registry(),
                        Err(error) => throw_provider_error(error),
                    }
                }
            }));
        let unregister_id = session_id;
        let unregister_provider: Option<Arc<dyn Fn(String) + Send + Sync>> =
            Some(Arc::new(move |name| {
                if let Some(core) = lookup_core(unregister_id) {
                    core.model_runtime.unregister_provider(&name);
                    core.refresh_current_model_from_registry();
                }
            }));
        let register_virtual_id = session_id;
        let register_virtual_model: Option<
            Arc<dyn Fn(kiana_session_core::virtual_models::VirtualModelDefinition) + Send + Sync>,
        > = Some(Arc::new(move |definition| {
            if let Some(core) = lookup_core(register_virtual_id) {
                match core.model_runtime.register_virtual_model(definition) {
                    Ok(()) => core.refresh_current_model_from_registry(),
                    Err(error) => throw_provider_error(error),
                }
            }
        }));
        let unregister_virtual_id = session_id;
        let unregister_virtual_model: Option<Arc<dyn Fn(String, String) + Send + Sync>> =
            Some(Arc::new(move |provider, id| {
                if let Some(core) = lookup_core(unregister_virtual_id) {
                    core.model_runtime.unregister_virtual_model(&provider, &id);
                    core.refresh_current_model_from_registry();
                }
            }));
        let provider_actions = kiana_extensions::runner::ProviderActions {
            register_provider,
            register_native_provider,
            unregister_provider,
            register_virtual_model,
            unregister_virtual_model,
        };

        runner.set_mcp_settings_env(self.core.effective_env.child_env());
        runner.bind_core(actions, context_actions, Some(provider_actions));
    }

    /// `_restoreToolsFromTranscript`：会话从持久化恢复时重建激活工具集 —— 收集全部
    /// system 消息提到过的工具名，从注册表补上「注册即激活」且未被提到的新工具，再按
    /// modifiers 与 allowlist 过滤后激活。
    pub(super) fn restore_tools_from_transcript(&self, modifiers: &[String]) {
        lock(&self.core.pending_tool_names).clear();
        let branch = self.core.branch();
        let has_history = branch
            .iter()
            .any(|entry| matches!(entry, SessionEntry::Message(_)));
        let system_messages: Vec<AgentMessage> = branch
            .into_iter()
            .filter_map(|entry| match entry {
                SessionEntry::Message(entry) if entry.message.role() == "system" => {
                    Some(entry.message)
                }
                _ => None,
            })
            .collect();
        if !system_messages.iter().any(|message| {
            matches!(message, AgentMessage::Standard(Message::System(system))
                if system.tools_added.is_some() || system.tools_removed.is_some())
        }) {
            if has_history {
                // Legacy histories without loadout metadata used the pre-family defaults.
                let names: Vec<String> = self
                    .core
                    .get_active_tool_names()
                    .into_iter()
                    .filter(|name| {
                        !is_delegation_tool_name(name)
                            || self
                                .core
                                .initial_active_tool_names
                                .as_ref()
                                .is_some_and(|initial| initial.contains(name))
                    })
                    .collect();
                self.core.set_active_tools(&names);
            }
            return;
        }
        let mut mentioned: HashSet<String> = HashSet::new();
        for message in &system_messages {
            if let AgentMessage::Standard(Message::System(system)) = message {
                if let Some(tools) = &system.tools_added {
                    mentioned.extend(tools.iter().map(|tool| tool.name.clone()));
                }
                if let Some(tools) = &system.tools_removed {
                    mentioned.extend(tools.iter().map(|tool| tool.name.clone()));
                }
            }
        }
        let new_tools: Vec<String> = lock(&self.core.tool_registry)
            .keys()
            .filter(|name| {
                !mentioned.contains(*name)
                    && !lock(&self.core.base_tool_definitions).contains_key(*name)
                    && self.core.is_activated_on_registration(name)
            })
            .cloned()
            .collect();
        let llm: Vec<Message> = convert_to_llm(&system_messages);
        let mut base: Vec<String> = get_current_tools(&llm)
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        base.extend(new_tools);
        let mut names = kiana_config::settings::tools::apply_tool_modifiers(&base, modifiers);
        if let Some(configured) = self.core.settings_manager.get_default_tools() {
            names.retain(|name| {
                !is_delegation_tool_name(name)
                    || configured.contains(name)
                    || modifiers
                        .iter()
                        .any(|modifier| modifier.strip_prefix('+') == Some(name))
            });
        }
        *lock(&self.core.pending_tool_names) = names
            .iter()
            .filter(|name| self.core.is_allowed_tool(name))
            .cloned()
            .collect();
        self.core.set_active_tools(&names);
    }
}
