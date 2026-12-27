//! Lifetimes of subscriptions and overrides bound to a live session.

use super::*;

impl AgentSession {
    // A session can navigate to another history without replacing Core. A new
    // history needs a fresh sender even when the old subscribers still exist.
    pub(crate) fn live_orchestration(
        &self,
    ) -> tokio::sync::broadcast::Sender<crate::work_engine::OrchestrationEvent> {
        let id = self.session_id();
        let mut bus = lock(&self.core.orchestration);
        if let Some((current, sender)) = bus.as_ref()
            && *current == id
        {
            return sender.clone();
        }
        let (sender, _) = tokio::sync::broadcast::channel(512);
        *bus = Some((id, sender.clone()));
        sender
    }

    /// Override the configured fallback models for subsequent runs in this session.
    /// An empty list disables fallback. `None` uses the current settings.
    pub fn set_fallback_models_override(&self, fallback_models_override: Option<Vec<String>>) {
        *lock(&self.core.fallback_models_override) = fallback_models_override;
    }

    /// 当前实际回答的模型：本轮切换过备用模型时返回备用模型。
    pub fn display_model(&self) -> Option<Model> {
        self.core.display_model()
    }
}
