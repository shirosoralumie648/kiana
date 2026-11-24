//! 实现会话替换后交给扩展的命令上下文。
//! AgentSession 创建此上下文，在保留扩展上下文的同时把消息派发给替换后的会话。

use super::*;

/// 会话替换后的命令上下文（`createReplacedSessionContext`）。
pub(super) struct SessionReplacedContext {
    pub(super) inner: Arc<dyn kiana_ext_api::types::ExtensionCommandContextApi>,
    pub(super) core: Weak<Core>,
}

impl kiana_ext_api::types::ExtensionContextApi for SessionReplacedContext {
    fn ui(&self) -> &dyn ExtensionUiContext {
        self.inner.ui()
    }
    fn mode(&self) -> ExtensionMode {
        self.inner.mode()
    }
    fn has_ui(&self) -> bool {
        self.inner.has_ui()
    }
    fn cwd(&self) -> &std::path::Path {
        self.inner.cwd()
    }
    fn session_manager(&self) -> &dyn ReadonlySessionManager {
        self.inner.session_manager()
    }
    fn model_registry(&self) -> &ModelRegistry {
        self.inner.model_registry()
    }
    fn model(&self) -> Option<Model> {
        self.inner.model()
    }
    fn scoped_models(&self) -> Vec<kiana_config::models::resolver::ScopedModel> {
        self.inner.scoped_models()
    }
    fn thinking_level(&self) -> Option<ModelThinkingLevel> {
        self.inner.thinking_level()
    }
    fn is_idle(&self) -> bool {
        self.inner.is_idle()
    }
    fn is_project_trusted(&self) -> bool {
        self.inner.is_project_trusted()
    }
    fn signal(&self) -> Option<CancellationToken> {
        self.inner.signal()
    }
    fn abort(&self) {
        self.inner.abort();
    }
    fn has_pending_messages(&self) -> bool {
        self.inner.has_pending_messages()
    }
    fn shutdown(&self) {
        self.inner.shutdown();
    }
    fn get_context_usage(&self) -> Option<kiana_ext_api::types::ContextUsage> {
        self.inner.get_context_usage()
    }
    fn compact(&self, options: Option<CompactOptions>) {
        self.inner.compact(options);
    }
    fn get_system_prompt(&self) -> String {
        self.inner.get_system_prompt()
    }
}

impl kiana_ext_api::types::ExtensionCommandContextApi for SessionReplacedContext {
    fn get_system_prompt_options(&self) -> BuildSystemPromptOptions {
        self.inner.get_system_prompt_options()
    }
    fn wait_for_idle(&self) -> kiana_ext_api::LocalBoxFuture<'static, ()> {
        self.inner.wait_for_idle()
    }
    fn new_session(
        &self,
        options: Option<kiana_ext_api::types::NewSessionOptions>,
    ) -> kiana_ext_api::LocalBoxFuture<'static, kiana_ext_api::types::NewSessionResult> {
        self.inner.new_session(options)
    }
    fn fork<'a>(
        &'a self,
        entry_id: &'a str,
        options: Option<kiana_ext_api::types::ForkOptions>,
    ) -> kiana_ext_api::LocalBoxFuture<'a, kiana_ext_api::types::NewSessionResult> {
        self.inner.fork(entry_id, options)
    }
    fn navigate_tree<'a>(
        &'a self,
        target_id: &'a str,
        options: Option<kiana_ext_api::types::NavigateTreeOptions>,
    ) -> kiana_ext_api::LocalBoxFuture<'a, kiana_ext_api::types::NewSessionResult> {
        self.inner.navigate_tree(target_id, options)
    }
    fn switch_session<'a>(
        &'a self,
        session_path: &'a str,
        options: Option<kiana_ext_api::types::SwitchSessionOptions>,
    ) -> kiana_ext_api::LocalBoxFuture<'a, kiana_ext_api::types::NewSessionResult> {
        self.inner.switch_session(session_path, options)
    }
    fn reload(&self) -> kiana_ext_api::LocalBoxFuture<'static, ()> {
        self.inner.reload()
    }
}

impl kiana_ext_api::types::ReplacedSessionContextApi for SessionReplacedContext {
    fn send_message(
        &self,
        message: SendMessageOptions,
    ) -> kiana_ext_api::LocalBoxFuture<'static, ()> {
        let future = self.send_message_checked(message);
        Box::pin(async move {
            let _ = future.await;
        })
    }
    fn send_user_message(
        &self,
        content: UserContent,
        options: Option<SendUserMessageOptions>,
    ) -> kiana_ext_api::LocalBoxFuture<'static, ()> {
        let future = self.send_user_message_checked(content, options);
        Box::pin(async move {
            let _ = future.await;
        })
    }
    /// TS `createReplacedSessionContext` 直接挂会话方法：`await ctx.sendMessage()` 在失败时
    /// 必须 reject（例如压缩中、"Agent is already processing"、无 API key）。
    fn send_message_checked(
        &self,
        message: SendMessageOptions,
    ) -> kiana_ext_api::LocalBoxFuture<'static, Result<(), String>> {
        let core = self.core.clone();
        Box::pin(async move {
            let Some(core) = core.upgrade() else {
                return Ok(());
            };
            let app_message = CustomMessage {
                role: kiana_session_core::messages::CustomRole::Custom,
                custom_type: message.message.custom_type,
                content: serde_json::to_value(&message.message.content)
                    .unwrap_or(serde_json::Value::Null),
                display: message.message.display,
                details: message.message.details,
                timestamp: now_ms() as f64,
            };
            core.send_custom_message(app_message, message.trigger_turn, message.deliver_as)
                .await
                .map_err(|error| error.to_string())
        })
    }
    fn send_user_message_checked(
        &self,
        content: UserContent,
        options: Option<SendUserMessageOptions>,
    ) -> kiana_ext_api::LocalBoxFuture<'static, Result<(), String>> {
        let core = self.core.clone();
        Box::pin(async move {
            let Some(core) = core.upgrade() else {
                return Ok(());
            };
            core.send_user_message(content, options)
                .await
                .map_err(|error| error.to_string())
        })
    }
}
