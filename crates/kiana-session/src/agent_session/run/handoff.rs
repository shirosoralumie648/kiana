//! Prompt delivery after the current run stops consuming its queue.

use super::*;

#[derive(Default)]
pub(in crate::agent_session) struct PromptQueueHandoff {
    closed: AtomicBool,
    collecting_start_notes: AtomicBool,
    reopened: tokio::sync::Notify,
    closing: tokio::sync::Notify,
    boundary_inputs: Mutex<Option<Vec<BoundaryInput>>>,
}

struct BoundaryInput {
    content: UserContent,
    options: SendUserMessageOptions,
}

struct CollectBoundaryInputs<'a>(&'a PromptQueueHandoff);

impl Drop for CollectBoundaryInputs<'_> {
    fn drop(&mut self) {
        // The dispatch future may be dropped before the callback returns.
        *lock(&self.0.boundary_inputs) = None;
    }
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
        self.closing.notify_waiters();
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
    // sendUserMessage returns synchronously. Do not let a spawned prompt race
    // the final queue check, or run input hooks inside the extension dispatch.
    pub(in crate::agent_session) async fn with_boundary_inputs<T>(
        &self,
        dispatch: impl std::future::Future<Output = T>,
    ) -> T {
        let handoff = &self.prompt_queue_handoff;
        // AgentEnd also fires after abort. Collect those inputs even when
        // closed so they cannot start a fresh turn after the run reopens.
        if !self.is_streaming_active() {
            return dispatch.await;
        }
        let guard = CollectBoundaryInputs(handoff);
        *lock(&handoff.boundary_inputs) = Some(Vec::new());
        let result = dispatch.await;
        let inputs = lock(&handoff.boundary_inputs).take().unwrap_or_default();
        drop(guard);
        for input in inputs {
            // Abort closes delivery until this run returns. Waiting for it to
            // reopen here would block the very run responsible for reopening it.
            let closing = handoff.closing.notified();
            if handoff.is_closed() {
                break;
            }
            tokio::select! {
                biased;
                () = closing => break,
                () = self.deliver_extension_input(input.content, Some(input.options)) => {}
            }
        }
        result
    }

    pub(in crate::agent_session) fn send_extension_user_message(
        self: Arc<Self>,
        content: UserContent,
        options: Option<SendUserMessageOptions>,
    ) {
        if let Some(options) = options.as_ref()
            && options.deliver_as.is_some()
            && let Some(inputs) = lock(&self.prompt_queue_handoff.boundary_inputs).as_mut()
        {
            inputs.push(BoundaryInput {
                content,
                options: options.clone(),
            });
            return;
        }
        spawn_local_dispatch(async move {
            self.deliver_extension_input(content, options).await;
        });
    }

    async fn deliver_extension_input(
        &self,
        content: UserContent,
        options: Option<SendUserMessageOptions>,
    ) {
        let error_runner = self.runner();
        if let Err(error) = self.send_user_message(content, options).await
            && let Some(runner) = error_runner
        {
            runner.emit_error(ExtensionError {
                extension_path: "<runtime>".to_string(),
                event: "send_user_message".to_string(),
                error: error.to_string(),
                stack: None,
            });
        }
    }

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
