//! Prompt delivery after the current run stops consuming its queue.

use super::*;

#[derive(Default)]
pub(in crate::agent_session) struct PromptQueueHandoff {
    closed: AtomicBool,
    reopened: tokio::sync::Notify,
}

impl PromptQueueHandoff {
    pub(in crate::agent_session) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub(super) fn reopen(&self) {
        self.closed.store(false, Ordering::SeqCst);
        self.reopened.notify_waiters();
    }

    pub(super) async fn wait(&self) {
        loop {
            // `notify_waiters` is observed from creation, even before the first poll.
            let reopened = self.reopened.notified();
            if !self.is_closed() {
                return;
            }
            reopened.await;
        }
    }
}

pub(super) struct RunPromptDelivery<'a>(pub(super) &'a Core);

impl Drop for RunPromptDelivery<'_> {
    fn drop(&mut self) {
        let core = self.0;
        // A run that ended before MessageEnd can still own a recovery seed.
        lock(&core.replay_seed).take();
        let was_active = core.is_agent_run_active.swap(false, Ordering::SeqCst);
        core.is_emitting_agent_settled
            .store(false, Ordering::SeqCst);
        core.prompt_queue_handoff.reopen();
        if was_active {
            core.resolve_idle_wait_if_idle();
        }
    }
}

impl Core {
    pub(in crate::agent_session) async fn wait_for_custom_message_delivery(&self) {
        // Settled handlers can send messages synchronously. The existing
        // settled dispatch defers triggers and persists non-triggering input.
        if !self.is_emitting_agent_settled.load(Ordering::SeqCst) {
            self.prompt_queue_handoff.wait().await;
        }
    }

    pub(super) async fn wait_for_prompt_delivery(&self, new_turn: bool) {
        loop {
            self.prompt_queue_handoff.wait().await;
            if !new_turn || !self.is_streaming_active() {
                return;
            }
            self.wait_for_idle().await;
        }
    }

    pub(super) async fn drain_deferred_settled_actions(&self) -> Result<(), AgentSessionError> {
        let deferred = std::mem::take(&mut *lock(&self.deferred_settled_actions));
        let mut result = Ok(());
        for action in deferred {
            let submitted = match action {
                DeferredSettledAction::Prompt {
                    text,
                    options,
                    replay_session_id,
                    requirement_source,
                } => {
                    self.wait_for_idle().await;
                    Box::pin(self.prompt_with_replay_session(
                        text,
                        options,
                        replay_session_id,
                        requirement_source,
                    ))
                    .await
                }
                DeferredSettledAction::CustomMessage {
                    message,
                    trigger_turn,
                    deliver_as,
                } => Box::pin(self.send_custom_message(message, trigger_turn, deliver_as)).await,
            };
            // A failed deferred action still reports an error without losing
            // the remaining inputs accepted during the settled event.
            if result.is_ok() {
                result = submitted;
            }
        }
        self.resolve_idle_wait_if_idle();
        result
    }
}

#[cfg(test)]
mod tests;
