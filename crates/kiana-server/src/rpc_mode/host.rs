//! Host interfaces that connect legacy RPC commands and events to agent sessions.

use std::sync::Arc;

use async_trait::async_trait;
use kiana_agent_core::QueueMode;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{ImageContent, Model, ModelThinkingLevel};
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::events::{InputSource, UserBashEvent, UserBashEventResult};
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, ResolvedCommand, SwitchSessionOptions};
use kiana_session::agent_session::{
    AgentSession, AgentSessionError, AgentSessionEventListener, AgentSessionUnsubscribe,
    ExecuteBashOptions, ExtensionBindings, ModelCycleResult, ModelMutationOptions,
    NavigateTreeOptions, PromptOptions, QueuedInputDisposition, SessionStats, TreeNavigationResult,
};
use kiana_session::agent_session_runtime::{ForkSessionResult, SessionReplacementResult};
use kiana_session::approval_broker::ApprovalDecisionKind;
use kiana_session::sdk::{PromptTemplate, Skill};
use kiana_session_core::session_manager::{SessionEntry, SessionHeader, SessionTreeNode};

/// RPC 服务端使用的会话门面。
///
/// TS 的 `mapCommandToSession` 直接读 `AgentSession` 的 getter/方法；Rust 侧的
/// [`AgentSession`] 已经提供了同样的一组方法，因此默认实现全部委托给
/// [`agent_session`](Self::agent_session)。测试用实现只需覆写实际用到的方法
/// （未覆写的默认体会调用 `agent_session()`）。
// `async-trait` 给每个方法生成带 `#[must_use]` 的 future，clippy 的 `double_must_use`
// 看不到宏内属性（与 `kiana-extensions::builtins`/`kiana-mcp` 的同类 allow 一致）。
#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait AgentSessionFacade: Send + Sync {
    /// 底层会话（默认实现的委托目标）。
    fn agent_session(&self) -> AgentSession;

    /// `session.model`。
    fn model(&self) -> Option<Model> {
        self.agent_session().model()
    }

    /// `session.thinkingLevel`。
    fn thinking_level(&self) -> ModelThinkingLevel {
        self.agent_session().thinking_level()
    }

    /// `session.isStreaming`。
    fn is_streaming(&self) -> bool {
        self.agent_session().is_streaming()
    }

    /// `session.isCompacting`。
    fn is_compacting(&self) -> bool {
        self.agent_session().is_compacting()
    }

    /// `session.steeringMode`。
    fn steering_mode(&self) -> QueueMode {
        self.agent_session().steering_mode()
    }

    /// `session.followUpMode`。
    fn follow_up_mode(&self) -> QueueMode {
        self.agent_session().follow_up_mode()
    }

    /// `session.sessionFile`。
    fn session_file(&self) -> Option<String> {
        self.agent_session().session_file()
    }

    /// `session.sessionId`。
    fn session_id(&self) -> String {
        self.agent_session().session_id()
    }

    /// `session.sessionName`。
    fn session_name(&self) -> Option<String> {
        self.agent_session().session_name()
    }

    /// `session.autoCompactionEnabled`。
    fn auto_compaction_enabled(&self) -> bool {
        self.agent_session().auto_compaction_enabled()
    }

    /// `session.messages`。
    fn messages(&self) -> Vec<AgentMessage> {
        self.agent_session().messages()
    }

    /// `session.messages.length`（O(1)，不克隆 transcript）。
    fn message_count(&self) -> usize {
        self.agent_session().message_count()
    }

    /// `session.pendingMessageCount`。
    fn pending_message_count(&self) -> usize {
        self.agent_session().pending_message_count()
    }

    /// `session.modelRuntime.getAvailableSnapshot()`。
    fn available_models(&self) -> Vec<Model> {
        self.agent_session()
            .model_runtime()
            .get_available_snapshot()
    }

    /// `session.setModel(model)`。
    async fn set_model(
        &self,
        model: Model,
        options: ModelMutationOptions,
    ) -> Result<(), AgentSessionError> {
        self.agent_session().set_model(model, options).await
    }

    /// `session.cycleModel()`（默认方向 `"forward"`）。
    async fn cycle_model(&self) -> Result<Option<ModelCycleResult>, AgentSessionError> {
        self.agent_session()
            .cycle_model("forward", ModelMutationOptions::default())
            .await
    }

    /// `session.setThinkingLevel(level)`。
    fn set_thinking_level(&self, level: ModelThinkingLevel, options: ModelMutationOptions) {
        self.agent_session().set_thinking_level(level, options);
    }

    /// `session.cycleThinkingLevel()`。
    fn cycle_thinking_level(&self, options: ModelMutationOptions) -> Option<ModelThinkingLevel> {
        self.agent_session().cycle_thinking_level(options)
    }

    /// `session.getAvailableThinkingLevels()`。
    fn get_available_thinking_levels(&self) -> Vec<ModelThinkingLevel> {
        self.agent_session().get_available_thinking_levels()
    }

    /// `session.setSteeringMode(mode)`。
    fn set_steering_mode(&self, mode: QueueMode) {
        self.agent_session().set_steering_mode(mode);
    }

    /// `session.setFollowUpMode(mode)`。
    fn set_follow_up_mode(&self, mode: QueueMode) {
        self.agent_session().set_follow_up_mode(mode);
    }

    /// `session.compact(customInstructions?)`。
    async fn compact(
        &self,
        custom_instructions: Option<String>,
    ) -> Result<kiana_session_core::compaction::CompactionResult, AgentSessionError> {
        self.agent_session().compact(custom_instructions).await
    }

    /// `session.setAutoCompactionEnabled(enabled)`。
    fn set_auto_compaction_enabled(&self, enabled: bool) {
        self.agent_session().set_auto_compaction_enabled(enabled);
    }

    /// `session.setAutoRetryEnabled(enabled)`。
    fn set_auto_retry_enabled(&self, enabled: bool) {
        self.agent_session().set_auto_retry_enabled(enabled);
    }

    /// `session.abortRetry()`。
    fn abort_retry(&self) {
        self.agent_session().abort_retry();
    }

    /// `session.prompt(text, options?)`。
    async fn prompt(&self, text: String, options: PromptOptions) -> Result<(), AgentSessionError> {
        self.agent_session().prompt(text, options).await
    }

    /// `session.steer(text, images?, { source: "rpc" })`。
    async fn steer(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        source: Option<InputSource>,
    ) -> Result<QueuedInputDisposition, AgentSessionError> {
        self.agent_session().steer(text, images, source).await
    }

    /// `session.followUp(text, images?, { source: "rpc" })`。
    async fn follow_up(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        source: Option<InputSource>,
    ) -> Result<QueuedInputDisposition, AgentSessionError> {
        self.agent_session().follow_up(text, images, source).await
    }

    /// `session.abort()`。
    async fn abort(&self) {
        self.agent_session().abort().await;
    }

    /// `session.verifyWork(workId)`：统一 Verification Gate。
    async fn verify_work(
        &self,
        work_id: kiana_session::subagent::WorkId,
    ) -> Result<kiana_session::subagent::WorkAcceptanceDecision, String> {
        self.agent_session().verify_work(work_id).await
    }

    /// `session.forceAcceptWork(workId, reason)`：用户覆盖，记录为未验证。
    async fn force_accept_work(
        &self,
        work_id: kiana_session::subagent::WorkId,
        reason: String,
    ) -> Result<kiana_session::subagent::work_store::WorkHeader, String> {
        self.agent_session()
            .force_accept_work(work_id, reason)
            .await
    }

    /// `session.finishWorkVerification(workId, accepted)`：人工拒绝/底层状态转换。
    async fn finish_work_verification(
        &self,
        work_id: kiana_session::subagent::WorkId,
        accepted: bool,
    ) -> Result<kiana_session::subagent::work_store::WorkHeader, String> {
        self.agent_session()
            .finish_work_verification(work_id, accepted)
            .await
    }

    /// `session.pendingApprovals(includeDecided)`。
    async fn pending_approvals(
        &self,
        include_decided: bool,
    ) -> Vec<kiana_session::approval_broker::ApprovalView> {
        self.agent_session()
            .pending_approvals(include_decided)
            .await
    }

    /// `session.approveWork(approvalId)`：同一 Run 继续。
    async fn approve_work(
        &self,
        approval_id: &str,
    ) -> Result<kiana_session::approval_broker::ApprovalView, String> {
        self.agent_session().approve_work(approval_id).await
    }

    /// `session.denyWork(approvalId, reason?)`：同一 Run 失败，工具不执行。
    async fn deny_work(
        &self,
        approval_id: &str,
        reason: Option<String>,
    ) -> Result<kiana_session::approval_broker::ApprovalView, String> {
        self.agent_session().deny_work(approval_id, reason).await
    }

    /// 无法写入拒绝时，仍要结束进程内的审批等待。
    fn release_denied_work_approval(&self, approval_id: &str) {
        self.agent_session()
            .approval_broker()
            .resolve_local(approval_id, ApprovalDecisionKind::Denied);
    }

    /// `session.waitForIdle()`。
    async fn wait_for_idle(&self) {
        self.agent_session().wait_for_idle().await;
    }

    /// `session.clearQueue()`。
    fn clear_queue(&self) -> (Vec<String>, Vec<String>) {
        self.agent_session().clear_queue()
    }

    /// `session.bashPermissionRefusal(command)`：用户 bash 也要经过同一权限判定。
    async fn bash_permission_refusal(&self, command: &str) -> Option<String> {
        self.agent_session().bash_permission_refusal(command).await
    }

    /// `session.executeBash(command, undefined, options)`。
    async fn execute_bash(
        &self,
        command: String,
        options: ExecuteBashOptions,
    ) -> Result<kiana_ext_api::tool_result::BashResult, AgentSessionError> {
        self.agent_session()
            .execute_bash(command, None, Some(options))
            .await
    }

    /// `session.userBashPermissionRefusal(command)`：用户亲手输入的 bash。
    ///
    /// 默认委托旧入口，保持未覆写门面的行为不变。
    async fn user_bash_permission_refusal(&self, command: &str) -> Option<String> {
        self.bash_permission_refusal(command).await
    }

    /// `session.executeUserBash(command, undefined, options)`：用户亲手输入的 bash。
    ///
    /// 默认委托旧入口，保持未覆写门面的行为不变。
    async fn execute_user_bash(
        &self,
        command: String,
        options: ExecuteBashOptions,
    ) -> Result<kiana_ext_api::tool_result::BashResult, AgentSessionError> {
        self.execute_bash(command, options).await
    }

    /// `session.recordBashResult(command, result, { excludeFromContext })`。
    fn record_bash_result(
        &self,
        command: String,
        result: &kiana_ext_api::tool_result::BashResult,
        exclude_from_context: Option<bool>,
    ) {
        self.agent_session()
            .record_bash_result(command, result, exclude_from_context);
    }

    /// `session.abortBash()`。
    fn abort_bash(&self) {
        self.agent_session().abort_bash();
    }

    /// `session.setSessionName(name)`。
    fn set_session_name(&self, name: &str) {
        self.agent_session().set_session_name(name);
    }

    /// `session.getSessionStats()`。
    fn get_session_stats(&self) -> SessionStats {
        self.agent_session().get_session_stats()
    }

    /// `session.exportToHtml(outputPath)`（RPC 不传第二个参数）。
    async fn export_html(&self, output_path: Option<String>) -> Result<String, AgentSessionError> {
        self.agent_session().export_to_html(output_path, None)
    }

    /// `session.getUserMessagesForForking()`。
    fn get_user_messages_for_forking(&self) -> Vec<(String, String)> {
        self.agent_session().get_user_messages_for_forking()
    }

    /// `session.getLastAssistantText()`。
    fn get_last_assistant_text(&self) -> Option<String> {
        self.agent_session().get_last_assistant_text()
    }

    /// `session.bindExtensions(bindings)`。
    async fn bind_extensions(&self, bindings: ExtensionBindings) {
        self.agent_session().bind_extensions(bindings).await;
    }

    /// `session.subscribe(listener)`。
    fn subscribe(&self, listener: AgentSessionEventListener) -> AgentSessionUnsubscribe {
        self.agent_session().subscribe(listener)
    }

    /// `session.agent`（TS 的公开字段）。
    ///
    /// RPC 模式用它建立 stdout 背压订阅（每个 agent 事件后等写链清空）。只有生产适配器
    /// 能提供；测试替身默认 `None`（不建立该订阅）。
    fn agent(&self) -> Option<kiana_agent_core::Agent> {
        None
    }

    /// `session.reload()`。
    async fn reload(&self) -> Result<(), AgentSessionError> {
        self.agent_session().reload(None).await
    }

    /// `session.navigateTree(targetId, options)`。
    async fn navigate_tree(
        &self,
        target_id: String,
        options: NavigateTreeOptions,
    ) -> Result<TreeNavigationResult, AgentSessionError> {
        self.agent_session().navigate_tree(target_id, options).await
    }

    /// `session.extensionRunner.getRegisteredCommands()`。
    fn registered_commands(&self) -> Vec<ResolvedCommand> {
        self.agent_session()
            .extension_runner()
            .get_registered_commands()
    }

    /// `session.promptTemplates`。
    fn prompt_templates(&self) -> Vec<PromptTemplate> {
        self.agent_session().prompt_templates()
    }

    /// `session.resourceLoader.getSkills().skills`。
    fn skills(&self) -> Vec<Skill> {
        self.agent_session().resource_loader().get_skills().skills
    }

    /// `session.sessionManager.getHeader()`。
    fn header(&self) -> Option<SessionHeader> {
        let manager = self.agent_session().session_manager();
        manager.get_header().cloned()
    }

    /// `session.sessionManager.getEntries()`。
    fn entries(&self) -> Vec<SessionEntry> {
        let manager = self.agent_session().session_manager();
        manager.get_entries()
    }

    /// `session.sessionManager.getTree()`。
    fn tree(&self) -> Vec<SessionTreeNode> {
        let manager = self.agent_session().session_manager();
        manager.get_tree()
    }

    /// `session.sessionManager.getLeafId()`。
    fn leaf_id(&self) -> Option<String> {
        let manager = self.agent_session().session_manager();
        manager.get_leaf_id().map(str::to_owned)
    }

    /// `session.sessionManager.getCwd()`。
    fn cwd(&self) -> String {
        let manager = self.agent_session().session_manager();
        manager.get_cwd().to_owned()
    }

    /// `session.extensionRunner.emitUserBash(event)`。
    async fn emit_user_bash(
        &self,
        event: UserBashEvent,
    ) -> Result<Option<UserBashEventResult>, String> {
        self.agent_session()
            .extension_runner()
            .emit_user_bash(event)
            .await
            .map_err(|error| error.to_string())
    }
}

/// RPC 服务端使用的运行时宿主。
// 同上：`async-trait` 的生成代码触发 `double_must_use`。
#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait RpcSessionHost: Send + Sync {
    /// 当前会话门面。
    fn session(&self) -> Arc<dyn AgentSessionFacade>;

    /// `runtimeHost.setRebindSession(fn)`。
    fn set_rebind_session(
        &self,
        callback: Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>,
    );

    /// `runtimeHost.newSession(options?)`。
    async fn new_session(
        &self,
        options: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String>;

    /// `runtimeHost.switchSession(sessionPath, options?)`。
    async fn switch_session(
        &self,
        session_path: String,
        options: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String>;

    /// Switch sessions and report whether the replacement opened as a read-only follower.
    ///
    /// Hosts that only support writable switches can use the default implementation.
    async fn switch_session_with_access(
        &self,
        session_path: String,
    ) -> Result<(SessionReplacementResult, bool), String> {
        self.switch_session(session_path, None)
            .await
            .map(|result| (result, false))
    }

    /// `runtimeHost.fork(entryId, options?)`。
    async fn fork(
        &self,
        entry_id: String,
        options: Option<ForkOptions>,
    ) -> Result<ForkSessionResult, String>;

    /// `runtimeHost.dispose()`。
    async fn dispose(&self);
}
