//! Prompt delivery after the current run stops consuming its queue.

use super::*;

#[derive(Default)]
pub(in crate::agent_session) struct PromptQueueHandoff {
    closed: AtomicBool,
    collecting_start_notes: AtomicBool,
    reopened: tokio::sync::Notify,
}

pub(super) struct StartNotes<'a>(&'a AtomicBool);

impl Drop for StartNotes<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl PromptQueueHandoff {
    pub(super) fn collect_start_notes(&self) -> StartNotes<'_> {
        self.collecting_start_notes.store(true, Ordering::SeqCst);
        StartNotes(&self.collecting_start_notes)
    }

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
    pub(in crate::agent_session) fn send_extension_message(
        self: Arc<Self>,
        message: CustomMessage,
        trigger_turn: Option<bool>,
        deliver_as: Option<DeliverAs>,
    ) {
        // sendMessage returns synchronously. A spawned task may first run after
        // the pre-request flush, even if it never waits on the prompt handoff.
        if trigger_turn == Some(false)
            && deliver_as != Some(DeliverAs::NextTurn)
            && self
                .prompt_queue_handoff
                .collecting_start_notes
                .load(Ordering::SeqCst)
        {
            let text = agent_message_text(&message.to_agent_message());
            lock(&self.pending_custom_messages).push(message);
            self.record_requirement_best_effort(&text, RequirementSource::System);
            return;
        }
        let error_runner = self.runner();
        spawn_local_dispatch(async move {
            if let Err(error) = self
                .send_custom_message(message, trigger_turn, deliver_as)
                .await
                && let Some(runner) = error_runner
            {
                Self::report_send_error(&runner, &error);
            }
        });
    }

    pub(in crate::agent_session) fn report_send_error(
        runner: &ExtensionRunner,
        error: &dyn std::fmt::Display,
    ) {
        runner.emit_error(ExtensionError {
            extension_path: "<runtime>".to_string(),
            event: "send_message".to_string(),
            error: error.to_string(),
            stack: None,
        });
    }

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
