//! 实现 Core 的构造、会话访问与工作上下文管理。
//! 会话内部通过这些方法读取状态、维护上下文证明并派发会话事件。

mod startup_context;
mod telemetry_init;
use startup_context::{read_registry, startup_continuity};

use super::memory_runtime::resolve_session_memory_resolution;
use super::nested_instructions::NestedInstructionState;
use super::*;
use crate::agent_session_runtime::TelemetryExportLoop;
use kiana_config::logging::LogSinkGuard;
use kiana_config::settings::ConfigLayersError;

pub(super) struct TelemetryLifecycle {
    export_enabled: bool,
    log_sink: Option<LogSinkGuard>,
    export_loop: Option<TelemetryExportLoop>,
}

impl AgentSession {
    pub(crate) fn telemetry_status(&self) -> (Vec<&'static str>, bool, usize, bool) {
        let lifecycle = lock(&self.core.telemetry_lifecycle);
        let signals = if lifecycle.as_ref().is_some_and(|state| state.export_enabled) {
            self.core.telemetry.export_signals()
        } else {
            Vec::new()
        };
        (
            signals,
            self.core.telemetry.capture_content(),
            self.core.telemetry.content_capture_max_chars(),
            lifecycle
                .as_ref()
                .is_some_and(|state| state.log_sink.is_some()),
        )
    }

    pub(crate) fn start_telemetry_export_loop(&self) {
        let mut lifecycle = lock(&self.core.telemetry_lifecycle);
        if let Some(lifecycle) = lifecycle.as_mut()
            && lifecycle.export_enabled
            && lifecycle.export_loop.is_none()
            && let Some(local) = session_thread::session_local_set()
        {
            lifecycle.export_loop = Some(TelemetryExportLoop::start(
                &local,
                Arc::clone(&self.core.telemetry),
            ));
        }
    }

    pub(crate) async fn finish_telemetry(&self) {
        let lifecycle = lock(&self.core.telemetry_lifecycle).take();
        if let Some(TelemetryLifecycle {
            export_enabled,
            export_loop,
            log_sink,
        }) = lifecycle
        {
            drop(log_sink);
            if let Some(export_loop) = export_loop {
                export_loop.stop_for_flush().await;
            }
            if export_enabled {
                self.flush_telemetry().await;
            }
        }
    }

    pub(crate) fn cancel_telemetry(&self) {
        let lifecycle = lock(&self.core.telemetry_lifecycle).take();
        drop(lifecycle);
    }
}

impl Core {
    pub(crate) fn check_policy_version(
        settings_manager: &SettingsManager,
    ) -> Result<(), ConfigLayersError> {
        match settings_manager.resolve_error() {
            Some(error @ ConfigLayersError::PolicyVersionTooNew { .. }) => Err(error),
            _ => Ok(()),
        }
    }

    pub(super) async fn new(
        config: AgentSessionConfig,
        effective_env: Option<Arc<EffectiveEnv>>,
        warn_prebuilt_runtime: bool,
        remote_tools: Option<Arc<kiana_tools::remote::tool_operations::RemoteToolOperations>>,
        background_probe: bool,
    ) -> Result<Self, String> {
        let startup_started = std::time::Instant::now();
        let AgentSessionConfig {
            agent,
            mut session_manager,
            settings_manager,
            cwd,
            scoped_models,
            resource_loader,
            custom_tools,
            model_runtime,
            cache_warmer,
            initial_active_tool_names,
            uses_default_tools,
            default_tool_modifiers,
            allowed_tool_names,
            excluded_tool_names,
            host_only_tool_names,
            structured_output_schema,
            base_tools_override,
            extension_runner_ref,
            session_start_event,
            memory: memory_options,
            memory_enabled_override,
            memory_writes,
            output_language,
            continuity: continuity_options,
            continuity_disabled,
            telemetry: telemetry_override,
        } = config;
        let (config_layers, effective_config, config_profile) =
            settings_manager.resolved_with_layers();
        Self::check_policy_version(&settings_manager).map_err(|error| error.to_string())?;
        let memory_resolution = resolve_session_memory_resolution(
            &settings_manager,
            &cwd,
            memory_enabled_override,
            memory_options.as_ref(),
            memory_writes.as_ref(),
            session_manager.is_persisted(),
        );
        let output_language_override = output_language.filter(|value| !value.trim().is_empty());
        let settings = settings_manager.get_settings();
        let continuity = startup_continuity(
            &settings_manager,
            &settings,
            continuity_options,
            continuity_disabled || remote_tools.is_some() || session_manager.is_read_only(),
            &session_manager.get_header_json(),
        );
        // I-02：先取会话文件 writer lease，再取 execution claim，最后才允许 canonical
        // 恢复修复。顺序不可交换：被拒绝的进程（另一个 writer/执行者）绝不能写合成
        // tool result；Busy 路径必须零写入。`acquire_existing_writer_lease` 只对已存在
        // 的会话文件取锁，新会话在第一次 append 时再取。
        let writer_lease_refusal = session_manager
            .acquire_existing_writer_lease()
            .err()
            .map(|error| error.to_string());
        let execution_refusal = writer_lease_refusal.or_else(|| {
            continuity.as_ref().and_then(|runtime| {
                runtime
                    .begin_session(session_manager.get_session_id())
                    .err()
            })
        });
        // plan / plan-mode 状态从会话里的 `plan-mode` 自定义条目恢复（最新的生效）。
        let plan_state = plan_state_from_entries(&session_manager.get_branch(None));
        let snapshot = Arc::new(SessionSnapshot::new(&session_manager));
        let (allowed_tools, allowlist_filters_mcp) = match allowed_tool_names {
            Some(names) => {
                let filters_mcp =
                    names.is_empty() || names.iter().any(|entry| entry.starts_with("mcp__"));
                let matcher = create_owned_tool_matcher(names.clone());
                (
                    Some(Arc::new(matcher) as Arc<dyn Fn(&str) -> bool + Send + Sync>),
                    filters_mcp,
                )
            }
            None => (None, false),
        };
        let excluded_tools = excluded_tool_names.map(|names| {
            let matcher = create_owned_tool_matcher(names.clone());
            Arc::new(matcher) as Arc<dyn Fn(&str) -> bool + Send + Sync>
        });
        // 虚拟模型路由失败没有钩子错误通道：在流函数入口注入一次失败，复刻 TS 里
        // `prepareRequest` reject 后 `handleRunFailure` 生成的错误 assistant 消息。
        let original_stream = agent.stream_function();
        let builtin_stream_function = Arc::ptr_eq(&original_stream, &stream_simple_stream_fn());
        // 子代理的模型请求必须走同一个鉴权入口；保存包装前的原始流函数。
        let subagent_original_stream_function = Arc::new(Mutex::new(Arc::clone(&original_stream)));
        let subagent_stream_is_builtin =
            Arc::new(std::sync::atomic::AtomicBool::new(builtin_stream_function));
        let pending_stream_error: Arc<Mutex<Option<kiana_ai::AiError>>> = Arc::default();
        let pending_attestations: Arc<Mutex<Vec<request_compile::Pending>>> =
            Arc::new(Mutex::new(Vec::new()));
        let pending_context_error: Arc<Mutex<Option<crate::work_context::ContextScopeError>>> =
            Arc::new(Mutex::new(None));
        let last_context_error: Arc<Mutex<Option<crate::work_context::ContextScopeError>>> =
            Arc::new(Mutex::new(None));
        let self_ref = Arc::new(Mutex::new(Weak::new()));
        // P3：审批等待者与默认 TTL；Broker 请求在 Core 上登记等待者，决定由
        // `decide_approval` 持久化后唤醒。
        let approval_waiters: crate::approval_broker::ApprovalWaiters =
            Arc::new(Mutex::new(HashMap::new()));
        let approval_ttl_ms = AtomicU64::new(crate::approval_broker::DEFAULT_APPROVAL_TTL_MS);
        // I-04：构造时的原始流函数如果是内建 `streamSimple`，它内部已经应用 request
        // policy；SDK/嵌入方传入的自定义 stream_fn 没有，需要在这里统一应用。两条路径
        // 都必须经过同一套能力门/预检/输出预算，不能靠调用方自觉。
        let session_id = session_manager.get_session_id().to_string();
        let (telemetry, export_enabled, log_sink) =
            telemetry_init::create(&settings, telemetry_override, &session_id);
        let mut startup =
            telemetry_init::StartupTimer::start_at(startup_started, Arc::clone(&telemetry));
        let fast_stream =
            fast_mode::wrap_stream(Arc::clone(&original_stream), Arc::clone(&self_ref));
        let policy_stream = wrap_stream_with_session_policy(
            reject_cancelled_stream(fast_stream),
            !builtin_stream_function,
            Arc::clone(&pending_stream_error),
            Arc::clone(&pending_attestations),
            Arc::clone(&pending_context_error),
            Arc::clone(&last_context_error),
            Arc::clone(&self_ref),
        );
        let standard_stream_function = telemetry_stream::wrap(policy_stream, &telemetry);
        agent.set_stream_function(Arc::clone(&standard_stream_function));
        // P2-C：宿主在构造后直接调用 `Agent::set_stream_function` 时，Agent 级守卫会把
        // 新函数重新包进同一套包装；否则替换流函数就绕过了 dispatch attestation。
        // 恢复本会话安装的包装（宿主先保存再还原）不重复包装。
        let stream_replacement_builtin: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
        {
            let guard_standard = Arc::clone(&standard_stream_function);
            let guard_error = Arc::clone(&pending_stream_error);
            let guard_attestations = Arc::clone(&pending_attestations);
            let guard_context_error = Arc::clone(&pending_context_error);
            let guard_last_error = Arc::clone(&last_context_error);
            let guard_class = Arc::clone(&stream_replacement_builtin);
            let guard_subagent_stream = Arc::clone(&subagent_original_stream_function);
            let guard_subagent_builtin = Arc::clone(&subagent_stream_is_builtin);
            let guard_original_stream = Arc::clone(&original_stream);
            let guard_self_ref = Arc::clone(&self_ref);
            agent.set_stream_function_guard(Some(Arc::new(move |replacement: StreamFn| {
                if Arc::ptr_eq(&replacement, &guard_standard) {
                    *lock(&guard_class) = None;
                    // 恢复本会话的包装：子代理也回到构造时的原始流函数。
                    *lock(&guard_subagent_stream) = Arc::clone(&guard_original_stream);
                    guard_subagent_builtin.store(builtin_stream_function, Ordering::SeqCst);
                    return replacement;
                }
                let builtin = Arc::ptr_eq(&replacement, &stream_simple_stream_fn());
                *lock(&guard_class) = Some(builtin);
                // 子代理与主 turn 共用宿主最新安装的流函数（鉴权/路由/headers）。
                *lock(&guard_subagent_stream) = Arc::clone(&replacement);
                guard_subagent_builtin.store(builtin, Ordering::SeqCst);
                wrap_stream_with_session_policy(
                    reject_cancelled_stream(fast_mode::wrap_stream(
                        replacement,
                        Arc::clone(&guard_self_ref),
                    )),
                    !builtin,
                    Arc::clone(&guard_error),
                    Arc::clone(&guard_attestations),
                    Arc::clone(&guard_context_error),
                    Arc::clone(&guard_last_error),
                    Arc::clone(&guard_self_ref),
                )
            })));
        }
        // 权限和工作区根来自设置管理器的有效配置。环境、钩子和目录来源使用同一快照的
        // 原始层栈，以保留逐层来源。调用方仍可在创建后通过 `set_permission_*` 应用命令行
        // 权限选项。
        let effective_env = effective_env.unwrap_or_else(|| {
            Arc::new(EffectiveEnv::from_layers(
                &config_layers,
                config_profile.as_ref().map(|(_, source)| *source),
                &EnvSnapshot::from_process(),
            ))
        });
        let permission_settings = effective_config.value().get("permissions");
        let permission_cwd = remote_tools
            .as_ref()
            .map_or(cwd.as_str(), |remote| remote.cwd());
        let permissions_disabled =
            PermissionEngine::configuration_disables(permission_cwd, permission_settings);
        let mut permissions = PermissionEngine::from_settings_and_flags(
            permission_cwd,
            permission_settings,
            &PermissionFlags::default(),
        )
        .map(Arc::new);
        // S0-A（I-03 Stage 2）：无配置时安装 always-on 工作区默认策略，不再回退到“无权限层 = 全部放行”。
        // `mode: "off"`（settings/env）是用户显式关闭，保留旧行为；这是唯一的关闭授权。
        if permissions.is_none() && !permissions_disabled {
            permissions = Some(Arc::new(PermissionEngine::new(PermissionPolicy::new(
                PermissionMode::Workspace,
                permission_cwd,
            ))));
        }
        startup.phase("config").await;
        // 第 10 周：持久记忆。默认关闭；只有显式配置/环境变量才创建目录与 service。
        // 构造失败（目录不可写、快照损坏）不让会话启动失败：记忆是增强能力，不是
        // 主循环的依赖；失败通过诊断可见，下一次显式 `/memory` 操作会重新报错。
        let project_trusted = settings_manager.is_project_trusted();
        let memory_options = &memory_resolution.options;
        let mut memory_diagnostics = Vec::new();
        let skip_project_memory = memory_options.root.is_none() && !project_trusted;
        let memory_result = if skip_project_memory {
            if memory_options.enabled {
                memory_diagnostics
                    .push("project memory skipped because project is not trusted".to_string());
            }
            SessionMemory::new_resolved_with_project_trust(
                &memory_resolution,
                &cwd,
                permissions.clone(),
                permissions_disabled,
                project_trusted,
            )
        } else {
            SessionMemory::new_resolved(
                &memory_resolution,
                &cwd,
                permissions.clone(),
                permissions_disabled,
            )
        };
        let memory = match memory_result {
            Ok(memory) => memory,
            Err(error) => {
                memory_diagnostics.push(format!("memory disabled: {error}"));
                None
            }
        };
        let mut custom_tools = custom_tools;
        if let Some(memory) = &memory {
            let memory = Arc::clone(memory);
            custom_tools.push(crate::memory_wiring::memory_tool_definition(memory));
        }
        let sandbox_override = SandboxSessionOverride::default();
        let resolve_sandbox = sandbox_config::deferred_host_resolver(
            config_layers.clone(),
            permissions.clone(),
            cwd.clone(),
            sandbox_override.clone(),
            settings_manager.agent_dir(),
        );
        let sandbox_resolution = if background_probe {
            tokio::task::spawn_blocking(resolve_sandbox)
                .await
                .map_err(|error| format!("cannot probe the session sandbox: {error}"))?
        } else {
            resolve_sandbox()
        };
        let execution_policy = Arc::new(sandbox_resolution.execution_policy.clone());
        let sandbox = sandbox_resolution.execution_manager();
        let config_fingerprint = effective_config.fingerprint().to_string();
        let config_origins = effective_config.origins().clone();
        let mut config_diagnostics_tail: Vec<String> = effective_env
            .diagnostics()
            .iter()
            .map(ToString::to_string)
            .collect();
        if warn_prebuilt_runtime {
            config_diagnostics_tail.push(PREBUILT_RUNTIME_ENV_WARNING.to_string());
        }
        config_diagnostics_tail.extend(memory_resolution.diagnostics.iter().cloned());
        config_diagnostics_tail.extend(memory_diagnostics);
        if let Some(refusal) = &execution_refusal {
            config_diagnostics_tail.push(format!("execution ownership: {refusal}"));
        }
        let mut config_diagnostics: Vec<String> = settings_manager
            .layer_load_diagnostics()
            .into_iter()
            .chain(
                effective_config
                    .diagnostics()
                    .iter()
                    .map(ToString::to_string),
            )
            .chain(config_diagnostics_tail.iter().cloned())
            .chain(super::config_watch::unsupported_setting_warnings(
                effective_config.value(),
            ))
            .collect();
        if let Some(engine) = permissions.as_deref() {
            setup::append_permission_rule_diagnostics(
                &mut config_diagnostics,
                engine,
                effective_config.diagnostics(),
            );
        }
        // Hooks：逐层注册以保留 local > project > user 的来源优先级。初始化失败只记
        // 诊断，不阻断会话启动。
        let event_listeners = Arc::new(Mutex::new(Vec::new()));
        let hook_audit = Arc::new(SessionHookAudit::new());
        let (hook_runner, hook_diagnostics) = build_hook_runner(
            &config_layers,
            &effective_config,
            &settings_manager,
            &cwd,
            Arc::clone(&hook_audit),
            &[],
        );
        config_diagnostics.extend(hook_diagnostics);
        let config_snapshot = ConfigSnapshot {
            fingerprint: config_fingerprint,
            origins: config_origins,
            diagnostics: config_diagnostics,
        };
        startup.phase("hooks").await;
        let shell_cwd = Arc::new(ShellCwdState::new(cwd.as_str()));
        let resource_loader_id = session_thread::register_loader(&resource_loader);
        startup.phase("session").await;
        let root_instructions = resource_loader.get_instructions();
        Ok(Core {
            provenance_sink: Mutex::default(),
            orchestration: Mutex::default(),
            agent,
            session_manager: Mutex::new(session_manager),
            session_override: Mutex::new(None),
            snapshot,
            shell_snapshot: OnceLock::new(),
            lsp_bridge: Mutex::new(None),
            fast_mode: Mutex::new(fast_mode::FastModeRuntime::new(
                settings_manager.get_fast_mode(),
                settings_manager.get_fast_mode_per_session_opt_in(),
            )),
            settings_manager,
            model_runtime,
            cache_warmer,
            cwd,
            shell_cwd,
            scoped_models: Mutex::new(scoped_models),
            initial_active_tool_names,
            uses_default_tools: uses_default_tools.unwrap_or(false),
            default_tool_modifiers,
            allowed_tools,
            allowlist_filters_mcp,
            excluded_tools,
            host_only_tool_names: Mutex::new(host_only_tool_names.into_iter().collect()),
            structured_output_schema,
            invocation: Mutex::new(structured_output::InvocationState::default()),
            cli_agent_definitions: Mutex::new(Vec::new()),
            ide_runtime: Mutex::new(None),
            git_status_snapshot: Mutex::new(None),
            base_tools_override,
            session_start_event: session_start_event.unwrap_or(SessionStartEvent {
                event_type: kiana_ext_api::events::SessionStartEventType::SessionStart,
                reason: kiana_ext_api::events::SessionStartReason::Startup,
                previous_session_file: None,
            }),
            extension_runner_ref,
            custom_tools,
            connection_tools: Mutex::new(Vec::new()),
            extension_runner: Mutex::new(None),
            extension_ui_context: Mutex::new(None),
            permissions: Mutex::new(permissions),
            workspace_confinement: Mutex::new(None),
            permissions_disabled,
            auto_approve_ask: AtomicBool::new(false),
            continue_after_reject: AtomicBool::new(false),
            unattended: AtomicBool::new(false),
            external_permission_handler: Mutex::new(None),
            additional_writable_roots: Mutex::new(Vec::new()),
            additional_readable_paths: Mutex::new(Vec::new()),
            workspace_config_layers: Mutex::new(config_layers),
            effective_env,
            workspace_edit_lock: Mutex::new(()),
            memory: Mutex::new(memory),
            memory_resolution: Mutex::new(memory_resolution),
            output_language_override,
            continuity,
            pending_checkpoints: Mutex::new(Vec::new()),
            side_session: Mutex::new(None),
            isolation_state_dirs: Mutex::new(std::collections::BTreeSet::new()),
            recovery_lock: tokio::sync::Mutex::new(()),
            recovery_report: Mutex::new(None),
            work_recovery: Mutex::new(None),
            initial_recovery: Mutex::new(None),
            pending_recovery: Mutex::new(None),
            interruption_guard: Mutex::new(None),
            replay_seed: Mutex::new(None),
            execution_refusal,
            run_sequence: AtomicU64::new(1),
            pending_memory_contexts: Mutex::new(Vec::new()),
            pending_instruction_overlays: Mutex::new(Vec::new()),
            nested_instructions: Mutex::new(NestedInstructionState::new(&root_instructions)),
            rules: Mutex::new(super::rules::rule_state(&root_instructions)),
            hook_runtime: Arc::new(HookRuntime::new(hook_runner, Arc::clone(&event_listeners))),
            hook_audit,
            read_state: read_registry(remote_tools.is_some()),
            remote_tools,
            execution_policy: Mutex::new(execution_policy),
            sandbox: Mutex::new(sandbox),
            sandbox_resolution: Mutex::new(sandbox_resolution),
            sandbox_override: Mutex::new(sandbox_override),
            config_snapshot: Mutex::new(config_snapshot),
            config_profile,
            config_diagnostics_tail,
            config_watch_cancel: CancellationToken::new(),
            extension_mode: Mutex::new(ExtensionMode::Print),
            extension_command_context_actions: Mutex::new(None),
            extension_abort_handler: Mutex::new(None),
            extension_shutdown_handler: Mutex::new(None),
            extension_error_listener: Mutex::new(None),
            extension_error_unsubscriber: Mutex::new(None),
            event_listeners,
            next_listener_id: AtomicU64::new(1),
            subscription: Mutex::new(None),
            is_agent_run_active: AtomicBool::new(false),
            agent_run_abort_requested: AtomicBool::new(false),
            is_before_settle: AtomicBool::new(false),
            abort_during_before_settle: AtomicBool::new(false),
            is_emitting_agent_settled: AtomicBool::new(false),
            overflow_recovery_attempted: AtomicBool::new(false),
            retry_attempt: AtomicU64::new(0),
            content_retry_attempt: AtomicU64::new(0),
            fallback_models_override: Mutex::new(None),
            fallback_turn: Mutex::default(),
            last_fast_mode_request: Mutex::default(),
            fast_mode_retry: Mutex::default(),
            turn_index: AtomicU64::new(0),
            idle_wait: Mutex::new(Vec::new()),
            last_queue_update: Mutex::new((Vec::new(), Vec::new())),
            pending_next_turn_messages: Mutex::new(Vec::new()),
            pending_custom_messages: Mutex::new(Vec::new()),
            pending_bash_messages: Mutex::new(Vec::new()),
            compaction_abort: Mutex::new(None),
            condensation_abort: Mutex::new(None),
            auto_compaction_abort: Mutex::new(None),
            branch_summary_abort: Mutex::new(None),
            retry_abort: Mutex::new(None),
            bash_abort: Mutex::new(Vec::new()),
            next_bash_id: AtomicU64::new(1),
            failed_response: Mutex::new(None),
            entry_ids_by_message: Mutex::new(IndexMap::new()),
            rewind_replay_strip_key: Mutex::new(None),
            boundary_dispatched_messages: Mutex::new(HashSet::new()),
            message_replacements: Mutex::new(IndexMap::new()),
            last_assistant_message: Mutex::new(None),
            last_activity_outcome: Mutex::new(AgentActivityOutcome::Completed),
            deferred_settled_actions: Mutex::new(Vec::new()),
            base_tool_definitions: Mutex::new(IndexMap::new()),
            task_delegator: Mutex::new(None),
            edit_tool_name: Mutex::new("edit".to_string()),
            tool_registry: Mutex::new(IndexMap::new()),
            custom_tool_names: Mutex::new(HashSet::new()),
            bundled_extension_tools: Mutex::new(HashSet::new()),
            pending_tool_refresh: AtomicBool::new(false),
            pending_tool_names: Mutex::new(IndexSet::new()),
            hidden_declarations: Mutex::new(HashSet::new()),
            tool_definitions: Mutex::new(IndexMap::new()),
            tool_prompt_snippets: Mutex::new(IndexMap::new()),
            tool_prompt_guidelines: Mutex::new(IndexMap::new()),
            commands: Mutex::new(CommandSources::default()),
            resource_loader_id: Some(resource_loader_id),
            skill_definitions: Mutex::new(Vec::new()),
            skill_comparison: Mutex::new(None),
            skill_tool: Mutex::new(None),
            skill_lookup: Mutex::default(),
            skill_state: Mutex::default(),
            touched_paths: Mutex::new(HashSet::new()),
            private_content: Arc::new(Mutex::new(private_content::PrivateTouchState::default())),
            plan_state: Mutex::new(plan_state),
            artifact_store: Mutex::new(None),
            request_notes: Mutex::default(),
            compiler: request_compile::Runtime::default(),
            compaction_gate: Mutex::new(CompactionGate::default()),
            pending_recovery_attachment: Mutex::new(None),
            pending_hook_contexts: Mutex::new(Vec::new()),
            pending_content_retry_reminder: Mutex::new(None),
            last_condensation: Mutex::new(None),
            last_context_revision: Mutex::new(None),
            telemetry,
            telemetry_lifecycle: Mutex::new(Some(TelemetryLifecycle {
                export_enabled,
                log_sink,
                export_loop: None,
            })),
            run_collector: Mutex::new(None),
            agent_run_span: Mutex::new(None),
            turn_span: Mutex::new(None),
            turn_tracker: Mutex::new(None),
            base_system_prompt_options: Mutex::new(None),
            run_system_prompt_options: Mutex::new(None),
            nested_tool_calls: Mutex::new(None),
            nested_result_replacements: Mutex::new(HashMap::new()),
            self_ref,
            registry_id: AtomicU64::new(0),
            subagent_original_stream_function,
            subagent_stream_is_builtin,
            standard_stream_function,
            stream_replacement_builtin,
            builtin_stream_function,
            pending_stream_error,
            pending_attestations,
            pending_context_error,
            last_context_error,
            approval_waiters,
            approval_ttl_ms,
            worker_approval_transport: Mutex::new(None),
            work_scope: Mutex::new(WorkScopeSnapshot::default()),
            pm_inspection: Mutex::default(),
            pm_sync: Mutex::new(Default::default()),
            pm_recall: Mutex::default(),
            pm_brief: Mutex::default(),
            pm_cards: AtomicBool::new(false),
            known_work_uids: Mutex::new(HashMap::new()),
            allow_degraded_scope: std::sync::atomic::AtomicBool::new(false),
            persistence_error: Mutex::new(None),
        })
    }

    /// 记录一次会话持久化失败（保留第一个错误，与 TS 的“异常立即中断”一致）。
    pub(super) fn record_persistence_error(&self, error: impl std::fmt::Display) {
        let mut slot = lock(&self.persistence_error);
        if slot.is_none() {
            *slot = Some(error.to_string());
        }
    }

    pub(super) fn take_persistence_error(&self) -> Option<String> {
        lock(&self.persistence_error).take()
    }

    /// 该消息是否是召回注入的 `<memory-context>` 参考消息。
    ///
    /// 用消息键（role/content/timestamp）而不是纯文本匹配：同一段文本可能是用户真实
    /// 输入，不能因为内容相同就被当成召回数据跳过持久化。
    /// 子目录指令按路径键入仓，识别消息时比较完整的 user 消息。
    pub(super) fn is_pending_memory_context(&self, message: &AgentMessage) -> bool {
        if message.role() != "user" {
            return false;
        }
        let key = message_key(message);
        lock(&self.pending_memory_contexts)
            .iter()
            .any(|pending| pending.message_key == key)
            || lock(&self.pending_instruction_overlays)
                .iter()
                .any(|pending| pending.message == *message)
    }

    /// 把本轮召回消息追加到请求副本（已存在同键消息时不重复）。
    ///
    /// 只修改请求副本，不写 canonical；`prepare_request` 的每条返回分支都要调用。
    /// 召回按 run 更新，子目录指令继续附加到后续 run，直到资源重载。
    pub(super) fn attach_pending_memory_overlays(&self, context: &mut AgentContext) {
        let mut overlays: Vec<AgentMessage> = lock(&self.pending_memory_contexts)
            .iter()
            .map(|pending| pending.message.clone())
            .collect();
        overlays.extend(
            lock(&self.pending_instruction_overlays)
                .iter()
                .map(|pending| pending.message.clone()),
        );
        for overlay in overlays {
            let key = message_key(&overlay);
            if !context
                .messages
                .iter()
                .any(|message| message_key(message) == key)
            {
                context.messages.push(overlay);
            }
        }
        lock(&self.rules).clear_pending_visible();
    }

    // -- 会话访问 -----------------------------------------------------------

    pub(super) fn with_session_mut<R>(&self, f: impl FnOnce(&mut SessionManager) -> R) -> R {
        // setup 进行中时，Core 路由的读写必须与 setup 持有的 `Arc<Mutex<...>>` 同步。
        if let Some(shared) = lock(&self.session_override).clone() {
            let mut guard = lock(&shared);
            return f(&mut guard);
        }
        let mut guard = lock(&self.session_manager);
        f(&mut guard)
    }

    pub(super) fn with_session<R>(&self, f: impl FnOnce(&SessionManager) -> R) -> R {
        if let Some(shared) = lock(&self.session_override).clone() {
            let guard = lock(&shared);
            return f(&guard);
        }
        let guard = lock(&self.session_manager);
        f(&guard)
    }

    pub(super) fn projection(&self) -> SessionProjection {
        self.with_session(SessionManager::build_session_projection)
    }

    /// 当前分支的完整投影 + 按 active Work 过滤后的请求视图。
    ///
    /// 所有“重建请求消息”的路径都必须经过这里，禁止直接使用
    /// `self.projection().messages`（V1.1 审计 F-02）。
    pub(super) fn scoped_request_projection(
        &self,
    ) -> (SessionProjection, crate::work_context::ScopedProjection) {
        let projection = self.projection();
        // 优先使用与门禁同一套 resolve_scope（含 work_uid/status/Degraded 元数据）；
        // 只有快照尚未刷新等异常情况下才退回纯历史过滤。
        let mut scoped = match self.resolve_scope_sync(&projection) {
            Ok(scoped) => scoped,
            Err(_) => {
                let branch = self.branch();
                let active = crate::work_context::active_work_from_entries(&branch);
                match active {
                    Some(active) => crate::work_context::scope_projection_with_history(
                        &projection,
                        &branch,
                        active,
                    ),
                    None => crate::work_context::active_work_uid_from_entries(&branch).map_or_else(
                        || crate::work_context::unscoped_projection(&projection),
                        |uid| {
                            crate::work_context::scope_projection_with_uid(
                                &projection,
                                &branch,
                                uid,
                            )
                        },
                    ),
                }
            }
        };
        self.select_desk_history(&projection, &mut scoped);
        // 回退截断处的 assistant 消息在请求里不再携带旧的思考块和签名。
        if let Some(key) = lock(&self.rewind_replay_strip_key).clone()
            && let Some(message) = scoped
                .messages
                .iter_mut()
                .find(|message| message_key(message) == key)
        {
            super::fallback_models::strip_replay_message(message);
        }
        (projection, scoped)
    }

    /// 刷新本次 run 的 Work 作用域快照（账本 header + 焦点/legacy 历史）。
    ///
    /// 每个 run 开始刷新一次；`create_work` / `set_active_work` / fork 等会话内变更会
    /// 主动失效。账本读取失败保留为 `ledger_error`，由 `resolve_scope` 判 Degraded。
    pub(super) async fn refresh_work_scope(&self) {
        if lock(&self.work_scope).loaded {
            return;
        }
        let mut snapshot = WorkScopeSnapshot {
            loaded: true,
            ..Default::default()
        };
        let store = self
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.work_store())
            .cloned();
        if let Some(store) = store {
            snapshot.store_present = true;
            let session_id = self.session_id();
            match crate::work_engine::records::read_records(&store, &session_id).await {
                Ok(records) => snapshot.add_records(records),
                Err(error) => snapshot.ledger_error = Some(error.to_string()),
            }
        }
        {
            let mut known = lock(&self.known_work_uids);
            for header in &snapshot.headers {
                known.insert(
                    (header.owner_conversation_id.clone(), header.work_id),
                    header.work_uid.clone(),
                );
            }
        }
        *lock(&self.work_scope) = snapshot;
    }

    /// 记录会话内已知的 `WorkId -> workUid` 映射，供 `set_active_work` 等同步路径补齐元数据。
    pub(super) fn record_known_work_uid(
        &self,
        session_id: &str,
        work_id: crate::subagent::WorkId,
        work_uid: String,
    ) {
        if !work_uid.trim().is_empty() {
            lock(&self.known_work_uids).insert((session_id.to_owned(), work_id), work_uid);
        }
    }

    /// 解析当前会话中 `work_id` 已知的规范 `workUid`（快照 → 缓存 → 分支历史标记）。
    pub(super) fn known_work_uid(&self, work_id: crate::subagent::WorkId) -> Option<String> {
        let session_id = self.session_id();
        {
            let snapshot = lock(&self.work_scope);
            if let Some(header) = snapshot.headers.iter().find(|header| {
                header.work_id == work_id && header.owner_conversation_id == session_id
            }) {
                return Some(header.work_uid.clone());
            }
        }
        if let Some(uid) = lock(&self.known_work_uids)
            .get(&(session_id, work_id))
            .cloned()
        {
            return Some(uid);
        }
        self.with_session(|manager| {
            crate::work_context::work_branch_rev(manager).find_map(|entry| {
                (crate::work_context::focus_work_id(entry) == Some(Some(work_id)))
                    .then(|| crate::work_context::focus_work_uid(entry).map(str::to_owned))
                    .flatten()
            })
        })
    }

    /// 返回当前焦点 Work 的活动 Run ID（仅在聚焦 Work 且账本记录存在活动 Run 时）。
    pub(super) fn active_work_run_id(&self) -> Option<String> {
        let (work_id, uid, legacy) = self.with_session(|manager| {
            let (work_id, uid, legacy) =
                crate::work_context::scope_focus(crate::work_context::work_branch_rev(manager));
            (work_id, uid.map(str::to_owned), legacy)
        });
        if legacy {
            return None;
        }
        let uid = uid.or_else(|| work_id.and_then(|id| self.known_work_uid(id)))?;
        let snapshot = lock(&self.work_scope);
        snapshot
            .current_works
            .iter()
            .find(|work| work.work_uid.as_str() == uid)
            .and_then(|work| work.active_run.as_ref().map(|run| run.0.clone()))
    }

    /// 会话内 Work 变更后失效快照（下一次 run 重新读取账本）。
    pub(super) fn invalidate_work_scope(&self) {
        *lock(&self.work_scope) = WorkScopeSnapshot::default();
    }

    /// 用当前快照解析作用域（同步；调用前必须 `refresh_work_scope`）。
    pub(super) fn resolve_scope_sync(
        &self,
        projection: &SessionProjection,
    ) -> Result<crate::work_context::ScopedProjection, crate::work_context::ContextScopeError> {
        let snapshot = lock(&self.work_scope).clone();
        let branch = self.branch();
        let (active, active_uid, legacy_enabled) =
            crate::work_context::scope_focus(branch.iter().rev());
        let focus_history = crate::work_context::has_focus_history(&branch);
        let work_enabled = focus_history
            || snapshot
                .headers
                .iter()
                .any(|header| header.created_by != "delegate" && !header.detached);
        let session_id = self.session_id();
        let input = crate::work_context::WorkScopeInput {
            active_work: active,
            legacy_enabled,
            allow_degraded: self
                .allow_degraded_scope
                .load(std::sync::atomic::Ordering::SeqCst),
            ledger_present: snapshot.store_present,
            ledger_error: snapshot.ledger_error.clone(),
            headers: &snapshot.headers,
            conversation_id: &session_id,
            focus_history,
            work_enabled,
        };
        crate::work_context::resolve_scope_with_current(
            projection,
            &branch,
            &input,
            active_uid,
            &snapshot.current_works,
        )
    }

    pub(super) fn bind_work_checkpoint(
        &self,
        manager: &SessionManager,
        checkpoint: &crate::work_context::WorkContextCheckpoint,
    ) -> Result<JsonValue, AgentSessionError> {
        let scope = lock(&self.work_scope);
        let run_id = checkpoint
            .work_uid
            .as_ref()
            .and_then(|uid| scope.checkpoint_runs.get(uid))
            .map(String::as_str);
        crate::work_context::bind_work_checkpoint(checkpoint, run_id, &manager.get_branch(None))
            .map(|checkpoint| crate::work_context::checkpoint_v3_data(&checkpoint))
            .ok_or_else(|| AgentSessionError::other("cannot bind work checkpoint to transcript"))
    }

    /// Applied 作用域下的压缩输入： (previous_summary, prior_covered, include_ids)。
    ///
    /// - 最新匹配 checkpoint 的摘要作为 previous_summary，其 covered 集合累计；
    /// - 没有 checkpoint 时，作用域内最新的旧全局压缩摘要作为 previous_summary；
    /// - 旧全局压缩条目从摘要输入中移除（其内容已由 previous_summary 代表）。
    pub(super) fn work_compaction_input(
        &self,
        history: &[kiana_session_core::session_manager::SessionEntry],
        scoped: &crate::work_context::ScopedProjection,
    ) -> (
        Option<String>,
        Vec<String>,
        std::collections::HashSet<String>,
    ) {
        let checkpoint = scoped.latest_checkpoint(history, &self.session_id());
        let (previous_summary, prior_covered, checkpoint_id) = match checkpoint {
            Some((entry_id, checkpoint)) => (
                Some(checkpoint.summary.clone()),
                checkpoint.covered_entry_ids.clone(),
                Some(entry_id),
            ),
            None => {
                let mut summary = None;
                for entry in history {
                    if let kiana_session_core::session_manager::SessionEntry::Compaction(compaction) =
                        entry
                        && scoped.included_entry_ids.iter().any(|id| id == entry.id())
                    {
                        summary = Some(compaction.summary.clone());
                    }
                }
                (summary, Vec::new(), None)
            }
        };
        let mut include: std::collections::HashSet<String> =
            scoped.included_entry_ids.iter().cloned().collect();
        if let Some(entry_id) = checkpoint_id {
            include.insert(entry_id);
        }
        for entry in history {
            if matches!(
                entry,
                kiana_session_core::session_manager::SessionEntry::Compaction(_)
            ) {
                include.remove(entry.id());
            }
        }
        (previous_summary, prior_covered, include)
    }

    /// run 起始的 WorkFocusRequired/Degraded 门禁：失败时零 provider 请求。
    pub(super) fn check_work_scope(&self) -> Result<(), crate::work_context::ContextScopeError> {
        self.resolve_scope_sync(&self.projection()).map(|_| ())
    }

    pub(super) fn set_context_error(&self, error: crate::work_context::ContextScopeError) {
        *lock(&self.pending_context_error) = Some(error.clone());
        *lock(&self.last_context_error) = Some(error);
    }

    /// 当前分支上最后一次显式选择的 Work（W-02）。
    ///
    /// 标记是 custom entry：不进入 LLM 上下文，只用于把历史片段归属到 Work。
    pub(super) fn active_work_id(&self) -> Option<crate::subagent::WorkId> {
        self.with_session(|manager| {
            crate::work_context::work_branch_rev(manager)
                .find_map(crate::work_context::focus_work_id)
                .flatten()
        })
    }

    /// 记录本次实际组装的请求副本摘要（W-02 可观测性）。
    pub(super) fn record_context_revision(
        &self,
        scoped: &crate::work_context::ScopedProjection,
        context: &AgentContext,
    ) {
        let llm = (self.agent.convert_to_llm())(context.messages.clone());
        let digest = crate::work_context::wire_digest(&llm);
        let token_estimate = estimate_messages_tokens(&context.messages);
        let revision = crate::work_context::build_context_revision(
            &self.session_id(),
            scoped,
            digest.clone(),
            token_estimate,
            now_ms().max(0) as u64,
        );
        *lock(&self.last_context_revision) = Some(revision);
        // 测试/宿主替换 transform 链时，prepare 的摘要就是实际分发内容（恒等 transform）；
        // 产品路径随后会被 transform 的 mint 覆盖成 post-transform 摘要。
        self.push_attestation_from_digest(crate::work_context::RequestPurpose::MainTurn, digest);
    }

    /// 压入一条 attestation（最多保留 8 条，避免长时间运行无限增长）。
    fn push_attestation_from_digest(
        &self,
        purpose: crate::work_context::RequestPurpose,
        digest: String,
    ) {
        let binding = self.compile_binding(purpose);
        let mut slot = lock(&self.pending_attestations);
        if purpose == crate::work_context::RequestPurpose::MainTurn {
            slot.retain(|item| item.attestation.purpose != purpose);
        }
        if slot.len() >= 8 {
            slot.remove(0);
        }
        slot.push(request_compile::Pending {
            attestation: crate::work_context::RequestAttestation {
                purpose,
                digest,
                created_at_ms: now_ms().max(0) as u64,
            },
            binding,
        });
    }

    /// Extensions may change the payload but cannot mint a missing prepare
    /// grant or silently move it into a different Work or permission scope.
    pub(super) fn mint_main_attestation(&self, messages: &[kiana_ai::types::Message]) {
        let digest = crate::work_context::wire_digest(messages);
        if let Some(pending) = lock(&self.pending_attestations)
            .iter_mut()
            .rev()
            .find(|p| p.attestation.purpose == crate::work_context::RequestPurpose::MainTurn)
        {
            pending.attestation.digest.clone_from(&digest);
        }
        if let Some(revision) = lock(&self.last_context_revision).as_mut() {
            revision.set_final_digest(digest);
        }
    }

    /// 为内部摘要调用签发 attestation（在每个 stream 调用前按实际 context 生成）。
    pub(super) fn attested_stream_fn(
        &self,
        purpose: crate::work_context::RequestPurpose,
    ) -> StreamFn {
        let inner = self.agent.stream_function();
        let core_id = self.registry_id.load(Ordering::SeqCst) as usize;
        Arc::new(move |model, context, options| {
            if let Some(core) = lookup_core(core_id) {
                let digest = crate::work_context::wire_digest(&context.as_context().messages);
                core.push_attestation_from_digest(purpose, digest);
            }
            Box::pin(fast_mode::INTERNAL_REQUEST.scope((), inner(model, context, options)))
        })
    }

    /// 子代理 / reviewer 的分发 wrapper：按子上下文逐次签发 `SubagentTurn`，
    /// 再用同一校验逻辑消费。
    /// 内层复用会话构造时的原始流函数（SDK 路径经 ModelRuntime 鉴权，内建
    /// `streamSimple` 自带 request policy），不复用父会话的 attestation 包装，
    /// 避免父会话的 pending 槽与 settings 头影响子请求。自定义流函数没有应用
    /// request policy，这里按 `builtin_stream_function` 补齐，与父请求同一套门。
    pub(super) fn attested_subagent_stream_fn(
        &self,
        archive: Option<kiana_tools::definition::archive::OutputArchive>,
    ) -> StreamFn {
        let inner = lock(&self.subagent_original_stream_function).clone();
        let apply_policy = !self.subagent_stream_is_builtin.load(Ordering::SeqCst);
        self.attested_child_stream(inner, apply_policy, archive)
    }

    /// 最近一次作用域/attestation 失败（typed）。
    pub(crate) fn last_context_error(&self) -> Option<crate::work_context::ContextScopeError> {
        lock(&self.last_context_error).clone()
    }

    /// `newEntries.find((e) => e.type === "compaction" && e.summary === summary)`。
    ///
    /// TS 的 `session_compact` 事件用**会话里第一条**摘要文本相同的压缩条目（旧条目也有
    /// 相同摘要时不会换成刚追加的那条）。
    pub(super) fn first_compaction_entry_by_summary(
        &self,
        summary: &str,
    ) -> Option<CompactionEntry> {
        self.with_session(|manager| {
            manager
                .get_entries()
                .into_iter()
                .find_map(|entry| match entry {
                    SessionEntry::Compaction(entry) if entry.summary == summary => Some(entry),
                    _ => None,
                })
        })
    }

    pub(super) fn branch(&self) -> Vec<SessionEntry> {
        self.with_session(|manager| manager.get_branch(None))
    }

    pub(super) fn session_id(&self) -> String {
        self.with_session(|manager| manager.get_session_id().to_string())
    }

    pub(super) fn session_file(&self) -> Option<String> {
        self.with_session(|manager| manager.get_session_file().map(str::to_string))
    }

    pub(super) fn session_name(&self) -> Option<String> {
        self.with_session(SessionManager::get_session_name)
    }

    pub(super) fn session_cwd(&self) -> String {
        self.shell_cwd.current().to_string_lossy().into_owned()
    }

    pub(super) fn runner(&self) -> Option<Arc<ExtensionRunner>> {
        lock(&self.extension_runner).clone()
    }

    pub(super) fn runner_required(&self) -> Arc<ExtensionRunner> {
        self.runner().expect("extension runner is installed")
    }

    pub(super) fn emit(&self, mut event: AgentSessionEvent) {
        if let AgentSessionEvent::AgentEnd {
            messages,
            will_retry,
        } = &mut event
            && !*will_retry
            && !self.agent_run_abort_requested.load(Ordering::SeqCst)
            && let Some(message) = messages.iter().rev().find_map(as_assistant)
        {
            *will_retry = self.will_retry_fast_mode(message);
        }
        if matches!(event, AgentSessionEvent::AgentSettled { .. }) {
            self.flush_checkpoint_mappings();
            *lock(&self.fallback_turn) = post_run::FallbackTurn::default();
            lock(&self.last_fast_mode_request).take();
            lock(&self.fast_mode_retry).take();
        }
        dispatch_session_event(&self.event_listeners, event);
    }

    pub(super) fn emit_queue_update(&self) {
        let (steering, follow_up) = {
            let mut last_update = lock(&self.last_queue_update);
            let snapshot = self
                .agent
                .tracked_messages(|_, message| agent_message_text(message));
            if *last_update == snapshot {
                return;
            }
            *last_update = snapshot.clone();
            snapshot
        };
        self.emit(AgentSessionEvent::QueueUpdate {
            steering,
            follow_up,
        });
    }
}

fn reject_cancelled_stream(stream: StreamFn) -> StreamFn {
    Arc::new(move |model, context, options| {
        if options
            .as_ref()
            .and_then(|options| options.base.signal.as_ref())
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Box::pin(async { Err(kiana_ai::AiError::aborted("Request cancelled")) });
        }
        stream(model, context, options)
    })
}
