//! 提供 AgentSession 的公开访问器和会话管理器覆盖入口。
//! 交互、RPC 和会话内部模块用这些方法读取会话状态。

use super::*;
use kiana_agent_core::AgentToolResult;
use kiana_config::cache::warmer::CacheWarmingStatus;
use kiana_protocol::result::PermissionDenial;
use kiana_resources::loader::instructions::InstructionsResult;
use session_thread::{unregister_core, unregister_loader};

impl AgentSession {
    pub(super) fn loader(&self) -> Arc<dyn ResourceLoader> {
        lookup_loader(self.resource_loader_id).expect("resource loader is registered")
    }

    /// 采集资源加载器里扩展命令/prompt/技能所需的数据（转调 [`Core`]）。
    pub(super) fn refresh_command_sources(&self) {
        self.core.refresh_command_sources_from_loader();
    }

    // -- 公开访问器 ---------------------------------------------------------

    /// 清除上一次宿主调用的输出、失败计数及权限拒绝记录。
    pub fn begin_invocation(&self) {
        *lock(&self.core.invocation) = structured_output::InvocationState::default();
    }

    pub fn structured_output(&self) -> Option<JsonValue> {
        lock(&self.core.invocation).structured_output.clone()
    }

    pub fn structured_output_schema(&self) -> Option<JsonValue> {
        self.core.structured_output_schema.clone()
    }

    pub fn structured_output_invalid_attempts(&self) -> u32 {
        lock(&self.core.invocation).invalid_attempts
    }

    pub fn structured_output_max_retries_exceeded(&self) -> bool {
        lock(&self.core.invocation).max_retries_exceeded()
    }

    pub fn permission_denials(&self) -> Vec<PermissionDenial> {
        lock(&self.core.invocation).permission_denials.clone()
    }

    pub fn permission_interrupted(&self) -> bool {
        lock(&self.core.invocation).permission_interrupted
    }

    /// 最后一个在当前宿主调用中结束的 assistant，调用开始时清空。
    pub fn last_invocation_assistant(&self) -> Option<kiana_ai::types::AssistantMessage> {
        lock(&self.core.invocation).last_assistant.clone()
    }

    pub fn last_invocation_stop_reason(&self) -> Option<StopReason> {
        lock(&self.core.invocation).last_stop_reason
    }

    pub fn set_external_permission_handler(
        &self,
        handler: Option<Arc<dyn ExternalPermissionHandler>>,
    ) {
        *lock(&self.core.external_permission_handler) = handler;
    }

    /// 读取 CLI `--agents` 注入的子代理定义列表。
    pub fn cli_agent_definitions(&self) -> Vec<crate::agent_definition::AgentDefinition> {
        lock(&self.core.cli_agent_definitions).clone()
    }

    /// 写入 CLI `--agents` 注入的子代理定义列表。
    pub fn set_cli_agent_definitions(
        &self,
        definitions: Vec<crate::agent_definition::AgentDefinition>,
    ) {
        *lock(&self.core.cli_agent_definitions) = definitions;
    }

    /// 读取会话绑定的 IDE 集成运行时句柄。
    pub fn ide_runtime(&self) -> Option<crate::integrations::ide::IdeRuntimeHandle> {
        lock(&self.core.ide_runtime).clone()
    }

    /// 绑定会话级的 IDE 集成运行时句柄（允许先建会话后连接 IDE）。
    pub fn set_ide_runtime(&self, runtime: Option<crate::integrations::ide::IdeRuntimeHandle>) {
        *lock(&self.core.ide_runtime) = runtime;
    }

    /// 读取会话启动时捕获的 `<git_status>` 系统提示快照。
    pub fn git_status_snapshot(&self) -> Option<String> {
        lock(&self.core.git_status_snapshot).clone()
    }

    /// 写入会话启动时捕获的 `<git_status>` 系统提示快照。
    pub fn set_git_status_snapshot(&self, snapshot: Option<String>) {
        *lock(&self.core.git_status_snapshot) = snapshot;
    }

    /// `modelRuntime`。
    pub fn model_runtime(&self) -> &ModelRuntime {
        &self.core.model_runtime
    }

    /// TS 的公开 `agent` 字段（`session.agent`）。
    /// `modes/rpc/rpc-mode.ts` 与 `modes/print-mode.ts` 额外订阅 `session.agent`，在每个
    /// agent 事件后 `await waitForRawStdoutBackpressure()`（stdout 背压）；没有这个访问器
    /// 时 `kiana-server` 无法复刻该订阅。
    pub fn agent(&self) -> Agent {
        self.core.agent.clone()
    }

    /// TS 的公开 `settingsManager` 字段（交互模式的 `/bug`、`/share` 等读取设置）。
    pub fn settings_manager(&self) -> SettingsManager {
        self.core.settings_manager.clone()
    }

    /// 当前会话的执行策略。
    pub fn execution_policy(&self) -> Arc<ExecutionPolicy> {
        self.core.execution_policy()
    }

    pub fn sandbox_status(&self) -> SandboxStatus {
        lock(&self.core.sandbox_resolution).status.clone()
    }

    pub fn sandbox_resolution(&self) -> SandboxResolution {
        lock(&self.core.sandbox_resolution).clone()
    }

    /// 设置会话级模式覆盖。传入 None 时恢复该字段的配置值。
    pub fn set_sandbox_mode_override(
        &self,
        mode: Option<SandboxMode>,
    ) -> Result<SandboxStatus, String> {
        self.core.update_sandbox_override(
            |candidate| candidate.mode = mode,
            |resolution| mode.map_or(Ok(()), |mode| resolution.validate_mode_override(mode)),
        )
    }

    /// 设置会话级后端覆盖。传入 None 时恢复该字段的配置值。
    pub fn set_sandbox_backend_override(
        &self,
        backend: Option<SandboxBackend>,
    ) -> Result<SandboxStatus, String> {
        self.core.update_sandbox_override(
            |candidate| candidate.backend = backend,
            |resolution| {
                backend.map_or(Ok(()), |backend| {
                    resolution.validate_backend_override(backend)
                })
            },
        )
    }

    pub fn reset_sandbox_override(&self) -> SandboxStatus {
        self.core
            .update_sandbox_override(
                |candidate| *candidate = SandboxSessionOverride::default(),
                |_| Ok(()),
            )
            .expect("sandbox reset does not validate overrides")
    }

    /// `subscribe(listener)`。
    pub fn subscribe(&self, listener: AgentSessionEventListener) -> AgentSessionUnsubscribe {
        let id = self.core.next_listener_id.fetch_add(1, Ordering::SeqCst);
        lock(&self.core.event_listeners).push((id, Arc::clone(&listener)));
        self.core.emit_sandbox_degradation();
        let listeners = Arc::downgrade(&self.core);
        Box::new(move || {
            if let Some(core) = listeners.upgrade() {
                let mut entries = lock(&core.event_listeners);
                if let Some(index) = entries.iter().position(|(candidate_id, candidate)| {
                    *candidate_id == id && Arc::ptr_eq(candidate, &listener)
                }) {
                    entries.remove(index);
                }
            }
        })
    }

    /// `dispose()`。
    /// 第 9 周：把内存遥测交给 OTLP exporter；没有 exporter 时 no-op。
    /// 应在 tokio runtime 退出前调用（`AgentSessionRuntime::dispose` 已接线）。
    pub async fn flush_telemetry(&self) {
        let _ = self.core.telemetry.flush().await;
    }

    /// 当前（或最近一次）run 的汇总；TUI 状态栏/评测使用。
    pub fn run_summary(&self) -> Option<kiana_agent_core::AgentRunSummary> {
        lock(&self.core.run_collector)
            .as_ref()
            .map(|collector| collector.summary())
    }

    /// 当前（或最近一次）run 的覆盖率（注册工具 vs 实际调用）。
    pub fn run_coverage(&self) -> Option<kiana_agent_core::AgentRunCoverage> {
        lock(&self.core.run_collector)
            .as_ref()
            .map(|collector| collector.coverage())
    }

    pub(crate) fn close_remote_tools(&self) {
        if let Some(remote) = &self.core.remote_tools {
            remote.close();
        }
    }

    pub fn dispose(&self) {
        // 技能激活只在会话内有效；销毁时全部撤销（`allowed-tools` 不会泄漏到后续会话）。
        self.core.end_skill_session();
        self.core.abort_retry();
        self.core.abort_compaction();
        self.core.abort_branch_summary();
        self.core.config_watch_cancel.cancel();
        self.core.cancel_background_model();
        self.core.cancel_pending_questions();
        for (_id, token) in lock(&self.core.bash_abort).iter() {
            token.cancel();
        }
        self.core.agent.abort();
        self.close_remote_tools();
        // 第 11 周后半：正常销毁时标记 clean shutdown（保留 claim、不消耗 attempt）。
        if let Some(continuity) = &self.core.continuity {
            continuity.shutdown();
        }
        if let Some(runner) = self.core.runner() {
            runner.invalidate(Some(
                "This extension ctx is stale after session replacement or reload. Do not use a captured kiana or command ctx after ctx.newSession(), ctx.fork(), ctx.switchSession(), or ctx.reload(). For newSession, fork, and switchSession, move post-replacement work into withSession and use the ctx passed to withSession. For reload, do not use the old ctx after await ctx.reload().".to_string(),
            ));
        }
        if let Some(subscription) = lock(&self.core.subscription).take() {
            subscription.unsubscribe();
        }
        lock(&self.core.event_listeners).clear();
        if let Some(warmer) = &self.core.cache_warmer {
            warmer.set_on_warmed(None);
            warmer.cancel();
        }
        let session_id = self.core.session_id();
        let _ = kiana_ai::session_resources::cleanup_session_resources(Some(session_id.as_str()));
        let registry_id = self.core.registry_id.load(Ordering::SeqCst) as usize;
        if registry_id != 0 {
            unregister_core(registry_id);
        }
        unregister_loader(self.resource_loader_id);
    }

    /// `refreshContext()`。
    pub fn refresh_context(&self) {
        let _activity = self.core.follower_activity();
        self.core.refresh_finalized_context();
    }

    /// `get state()`。
    pub fn state(&self) -> kiana_agent_core::types::AgentState {
        self.core.agent.state()
    }

    /// 当前会话的 shell cwd，随内建 bash 工具中的 `cd` 更新。
    /// bash 工具发现目录越界或失效时，会将它重置为会话启动目录。
    pub fn session_cwd(&self) -> String {
        self.core.session_cwd()
    }

    /// `cacheWarmingStatus`。
    pub fn cache_warming_status(&self) -> Option<CacheWarmingStatus> {
        self.core.cache_warmer.as_ref().map(CacheWarmer::status)
    }

    /// `setCacheWarmingMode(mode)`。
    pub fn set_cache_warming_mode(&self, mode: kiana_config::settings::schema::CacheWarmingMode) {
        self.core.settings_manager.set_cache_warming_mode(mode);
        if let Some(warmer) = &self.core.cache_warmer {
            warmer.on_mode_changed();
        }
    }

    /// `get model()`。
    pub fn model(&self) -> Option<Model> {
        self.core.current_model()
    }

    /// `get thinkingLevel()`。
    pub fn thinking_level(&self) -> ModelThinkingLevel {
        self.core.agent.thinking_level()
    }

    /// `get routedModel()`。
    pub fn routed_model(&self) -> Option<RoutedModel> {
        self.core.routed_model()
    }

    /// `get isStreaming()`。
    pub fn is_streaming(&self) -> bool {
        self.core.is_streaming_active()
    }

    /// `get isIdle()`。
    pub fn is_idle(&self) -> bool {
        self.core.is_idle()
    }

    /// `get systemPrompt()`。
    pub fn system_prompt(&self) -> String {
        self.core.system_prompt_inner()
    }

    /// Effective model output language, using `auto` when the launcher and settings omit it.
    pub fn output_language(&self) -> String {
        self.core.output_language()
    }

    /// `get retryAttempt()`。
    pub fn retry_attempt(&self) -> u64 {
        self.core.retry_attempt.load(Ordering::SeqCst)
    }

    /// `getActiveToolNames()`。
    pub fn get_active_tool_names(&self) -> Vec<String> {
        if self.core.side_active() {
            return Vec::new();
        }
        self.core.get_active_tool_names()
    }

    /// 设置 plan / plan-mode 状态（宿主或 plan-mode 扩展的显式入口）。
    ///
    /// 下一次 pruning / 压缩恢复读取新值；不写会话文件（扩展用 `appendEntry("plan-mode")`
    /// 持久化，会话启动时会自动恢复）。
    pub fn set_plan_state(&self, state: SessionPlanState) {
        *lock(&self.core.plan_state) = state;
    }

    /// 当前 plan 状态（`content` 缺失时按 `path` 读取）。
    pub fn plan_state(&self) -> SessionPlanState {
        self.core.plan_state_snapshot()
    }

    /// 激活一个技能（宿主入口，例如 cron turn 的 `skills` 列表）。
    ///
    /// 等价于用户 `/skill:<name>`：校验 `user-invocable` 并登记激活，`allowed-tools`
    /// 立即生效。没有加载技能或名字未知时返回可操作错误。
    pub fn activate_skill(&self, name: &str) -> Result<(), String> {
        let definition = self.core.skill_definition(name);
        if let Some(definition) = definition.as_ref() {
            self.core.validate_skill_overrides(definition)?;
        }
        let guard = lock(&self.core.skill_tool);
        let Some(tool) = guard.as_ref() else {
            return Err("no skills are loaded for this session".to_string());
        };
        tool.activate_user(name, "")
            .map_err(|error| error.to_string())?;
        drop(guard);
        self.core.sync_skill_runtime();
        if let Some(definition) = definition.as_ref() {
            self.core.emit_skill_support_notice(definition);
        }
        Ok(())
    }

    /// 撤销一个技能的激活（`allowed-tools` 立即失效，同一请求重新回到 `Ask`）。
    ///
    /// 返回是否找到并撤销。用户入口是 `/skill:deactivate <name>`；宿主也可以直接调用。
    pub fn deactivate_skill(&self, name: &str) -> bool {
        let deactivated = lock(&self.core.skill_tool)
            .as_ref()
            .is_some_and(|tool| tool.deactivate(name));
        if deactivated {
            self.core.sync_skill_runtime();
        }
        deactivated
    }

    /// 设置技能激活 TTL（`None` 表示直到显式撤销/会话结束）。
    ///
    /// 生产配置入口是 settings 的 `skills.activationTtlSeconds`（构造/刷新时应用）；
    /// 这里供宿主运行期覆盖。
    pub fn set_skill_activation_ttl(&self, ttl: Option<std::time::Duration>) {
        if let Some(tool) = lock(&self.core.skill_tool).as_ref() {
            tool.set_ttl(ttl);
        }
    }

    /// 当前有效技能激活（诊断/UI）。
    pub fn active_skill_activations(
        &self,
    ) -> Vec<kiana_resources::skills::activation::SkillActivation> {
        lock(&self.core.skill_tool)
            .as_ref()
            .map(|tool| tool.active_activations(kiana_resources::skills::activation::now_utc()))
            .unwrap_or_default()
    }

    /// 当前 run 的 W3C `traceparent`（bash 子进程注入/诊断；没有活动 run 时为 `None`）。
    pub fn current_traceparent(&self) -> Option<String> {
        self.core
            .telemetry
            .current_trace_context()
            .map(|trace| trace.traceparent.to_header())
    }

    /// `getCallableToolNames()`。
    pub fn get_callable_tool_names(&self) -> Vec<String> {
        if self.core.side_active() {
            return Vec::new();
        }
        self.core
            .get_callable_tools()
            .into_iter()
            .map(|tool| tool.name)
            .collect()
    }

    /// `getAllTools()`。
    pub fn get_all_tools(&self) -> Vec<ToolInfo> {
        self.core.get_all_tools()
    }

    /// `getToolDefinition(name)`。
    pub fn get_tool_definition(&self, name: &str) -> Option<ToolDefinition> {
        if self.core.side_active() {
            return None;
        }
        // TS 的 `refreshTools()` 立即重建注册表；Rust 的刷新推迟到读取点（避开扩展派发期
        // 的重入），因此这里与 `getAllTools`/`getActiveToolNames` 一样先冲刷。
        self.core.flush_pending_tool_refresh();
        if !self.core.visible_in_tool_catalog(name) {
            return None;
        }
        let mut definition = lock(&self.core.tool_definitions)
            .get(name)?
            .definition
            .clone();
        self.core.apply_dynamic_tool_definition(&mut definition);
        Some(definition)
    }

    /// 更新宿主专用工具名单，并立即重建模型端的工具清单。
    pub fn set_host_only_tool_names(&self, names: Vec<String>) {
        *lock(&self.core.host_only_tool_names) = names.into_iter().collect();
        self.core.refresh_tool_registry(None, false);
    }

    /// 列出宿主可查找的 MCP 工具，包括宿主专用工具。
    pub fn list_mcp_tool_names(&self) -> Vec<String> {
        self.core.flush_pending_tool_refresh();
        let mut names: Vec<_> = lock(&self.core.tool_definitions)
            .keys()
            .filter(|name| is_mcp_tool_name(name))
            .cloned()
            .collect();
        names.sort();
        names
    }

    /// 直接调用注册的工具定义，供宿主执行 MCP 权限回调等操作。
    pub async fn execute_tool_for_host(
        &self,
        name: &str,
        args: JsonValue,
        signal: Option<CancellationToken>,
    ) -> Result<AgentToolResult<JsonValue>, AgentSessionError> {
        if self.core.side_active() {
            return Err(AgentSessionError::other(side::SIDE_TOOLS_DENIED));
        }
        if let Some(reason) = self
            .core
            .workspace_tool_confinement_refusal(name, args.clone())
        {
            return Err(AgentSessionError::other(reason));
        }
        let definition = self
            .get_tool_definition(name)
            .ok_or_else(|| AgentSessionError::Other(format!("Tool not found: {name}")))?;
        let call_id = uuid::Uuid::new_v4().to_string();
        let execution = definition.execute.execute(
            &call_id,
            args,
            signal.as_ref(),
            None,
            kiana_tools::definition::missing_tool_context(),
        );
        kiana_tools::read::with_read_scope(self.session_id(), execution)
            .await
            .map_err(|error| AgentSessionError::Other(error.message))
    }

    /// `setActiveToolsByName(toolNames)`。
    pub fn set_active_tools_by_name(&self, tool_names: Vec<String>) {
        if !self.core.side_active() {
            self.core.set_active_tools_by_name(&tool_names);
        }
    }

    /// `get isCompacting()`。
    pub fn is_compacting(&self) -> bool {
        self.core.is_compacting()
    }

    /// `get messages()`。
    pub fn messages(&self) -> Vec<AgentMessage> {
        self.core.agent.messages()
    }

    /// `messages.length`（O(1)，不克隆 transcript）。
    pub fn message_count(&self) -> usize {
        self.core.agent.message_count()
    }

    /// `get steeringMode()`。
    pub fn steering_mode(&self) -> QueueMode {
        self.core.agent.steering_mode()
    }

    /// `get followUpMode()`。
    pub fn follow_up_mode(&self) -> QueueMode {
        self.core.agent.follow_up_mode()
    }

    /// `get sessionFile()`。
    pub fn session_file(&self) -> Option<String> {
        self.core.session_file()
    }

    /// `get sessionId()`。
    pub fn session_id(&self) -> String {
        self.core.session_id()
    }

    /// `get sessionName()`。
    pub fn session_name(&self) -> Option<String> {
        self.core.session_name()
    }

    /// `get scopedModels()`。
    pub fn scoped_models(&self) -> Vec<ScopedModel> {
        lock(&self.core.scoped_models).clone()
    }

    /// `setScopedModels(scopedModels)`。
    pub fn set_scoped_models(&self, scoped_models: Vec<ScopedModel>) {
        *lock(&self.core.scoped_models) = scoped_models;
    }

    /// `get promptTemplates()`。
    pub fn prompt_templates(&self) -> Vec<PromptTemplate> {
        self.core.prompt_templates_snapshot()
    }

    /// `get resourceLoader()`。
    pub fn resource_loader(&self) -> Arc<dyn ResourceLoader> {
        self.loader()
    }

    /// 返回根指令和本会话已注入的子目录指令原文及诊断。
    pub fn instruction_snapshot(&self) -> InstructionsResult {
        self.core.instruction_snapshot()
    }

    /// `get extensionRunner()`。
    pub fn extension_runner(&self) -> Arc<ExtensionRunner> {
        self.core.runner_required()
    }

    /// `get sessionManager()`（返回当前状态的快照管理器）。
    pub fn session_manager(&self) -> Arc<dyn ReadonlySessionManager> {
        if let Some(side) = lock(&self.core.side_session).active.as_ref() {
            return Arc::clone(&side.snapshot) as Arc<dyn ReadonlySessionManager>;
        }
        Arc::clone(&self.core.snapshot) as Arc<dyn ReadonlySessionManager>
    }

    /// TS 的 `sessionManager` 是公开的可变字段（测试/嵌入方直接调用 `appendMessage` 等）。
    /// Rust 的变更方法需要 `&mut self`，因此用闭包暴露同一对象；快照视图在调用后刷新。
    pub fn with_session_manager_mut<R>(&self, f: impl FnOnce(&mut SessionManager) -> R) -> R {
        let _activity = self.core.follower_activity();
        self.core.with_session_mut(f)
    }

    /// `newSession({ setup })` 期间把 Core 的会话读写重定向到 setup 持有的共享管理器。
    pub(crate) fn set_session_override(&self, manager: Option<Arc<Mutex<SessionManager>>>) {
        *lock(&self.core.session_override) = manager;
    }

    /// `hasExtensionHandlers(eventType)`。
    pub fn has_extension_handlers(&self, event_type: &str) -> bool {
        self.core
            .runner()
            .is_some_and(|runner| runner.has_handlers(event_type))
    }

    pub fn cwd(&self) -> &std::path::Path {
        std::path::Path::new(&self.core.cwd)
    }
}
