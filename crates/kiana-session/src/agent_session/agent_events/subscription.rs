//! Bridges ordered agent events to the session thread.

use super::*;
use kiana_agent_core::agent::AgentPersistenceListener;

impl Core {
    pub(super) fn subscribe_agent_events(&self, session_id: usize, bridge: SessionThreadBridge) {
        let listener: AgentPersistenceListener = Arc::new(move |event, delivery, _signal| {
            let bridge = bridge.clone();
            Box::pin(async move {
                if let Err(error) = bridge
                    .dispatch_detached(move || async move {
                        if let Some(core) = lookup_core(session_id) {
                            core.handle_agent_event(event, delivery).await;
                        }
                    })
                    .await
                {
                    log_bridge_error("session event dispatch failed", error);
                }
            })
        });
        let subscription = self.agent.subscribe_with_delivery(listener);
        *lock(&self.subscription) = Some(subscription);
    }
}
