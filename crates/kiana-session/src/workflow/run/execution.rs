//! Advance through workflow nodes and durably publish results, gates and failures.

use super::*;

impl WorkflowRun {
    /// Executes until pausing, reaching a human gate, or finishing the run.
    pub async fn run_until_blocked(&self) -> Result<WorkflowStatus, WorkflowError> {
        self.run_until_blocked_with_cancel(&CancellationToken::new())
            .await
    }

    /// Execute nodes until blocked, finished, failed, or cancelled via `cancel` or [`Self::cancel`].
    pub async fn run_until_blocked_with_cancel(
        &self,
        cancel: &CancellationToken,
    ) -> Result<WorkflowStatus, WorkflowError> {
        loop {
            if self.status() == WorkflowStatus::Ready
                && !cancel.is_cancelled()
                && !self.0.cancel.is_cancelled()
            {
                self.authorize().await?;
            }
            let step = {
                let mut state = self.0.state.borrow_mut();
                if state.status() != WorkflowStatus::Ready {
                    return Ok(state.status());
                }
                if cancel.is_cancelled() || self.0.cancel.is_cancelled() {
                    if let Destination::Node(id) = &state.destination {
                        state.failure = Some((id.clone(), CANCELLED_MESSAGE.into()));
                    }
                    return Ok(state.status());
                }
                self.prepare_step(&mut state)?
            };
            let Some((node, context, inputs, feedback)) = step else {
                return self.publish_blocked_status().await;
            };
            let guard = ActiveStep(&self.0.state);
            self.emit(WorkflowEvent::NodeStarted {
                run_id: self.0.run_id.clone(),
                node_id: node.id.clone(),
                graph_revision: self.graph_revision(),
            });
            let step_cancel = self.0.cancel.child_token();
            let _step_guard = step_cancel.clone().drop_guard();
            let executor = Executor {
                host: self.0.host.as_ref(),
                run_id: self.id(),
                graph_revision: self.graph_revision(),
                command_seq: std::cell::Cell::new(self.command_count()),
                allowed_scope: &self.0.allowed_scope,
                feedback: feedback.as_deref(),
                cancel: &step_cancel,
            };
            let result = {
                let step_fut = executor.execute(&node, &inputs, &context);
                tokio::pin!(step_fut);
                tokio::select! {
                    biased;
                    result = &mut step_fut => result,
                    () = cancel.cancelled() => {
                        step_cancel.cancel();
                        match tokio::time::timeout(CANCEL_DRAIN_TIMEOUT, &mut step_fut).await {
                            Ok(result) => result,
                            Err(_) => Err(WorkflowError::Execution {
                                node_id: node.id.clone(),
                                message: CANCELLED_MESSAGE.into(),
                            }),
                        }
                    }
                }
            };
            let (completed, failed) = {
                let mut state = self.0.state.borrow_mut();
                match result {
                    _ if cancel.is_cancelled() || self.0.cancel.is_cancelled() => {
                        let msg = CANCELLED_MESSAGE.to_owned();
                        state.failure = Some((node.id.clone(), msg.clone()));
                        (None, Some((node.id, msg)))
                    }
                    Ok(evaluation) => (Some((node.id, evaluation)), None),
                    Err(error) => {
                        let msg = error.to_string();
                        state.failure = Some((node.id.clone(), msg.clone()));
                        (None, Some((node.id, msg)))
                    }
                }
            };
            let published_node = if let Some((node_id, evaluation)) = completed {
                self.publish_step(&node_id, &inputs, &evaluation).await?;
                Some(node_id)
            } else {
                None
            };
            drop(guard);
            let graph_revision = self.graph_revision();
            if let Some(node_id) = published_node {
                self.emit(WorkflowEvent::NodeCompleted {
                    run_id: self.0.run_id.clone(),
                    node_id,
                    graph_revision,
                });
                if let WorkflowStatus::Finished { outcome, .. } = self.status() {
                    self.emit(WorkflowEvent::Finished {
                        run_id: self.0.run_id.clone(),
                        outcome,
                        graph_revision,
                    });
                }
            } else if let Some((node_id, message)) = failed {
                self.persist_failure(&node_id, &message).await?;
                self.emit(WorkflowEvent::NodeFailed {
                    run_id: self.0.run_id.clone(),
                    node_id,
                    message,
                    graph_revision,
                });
            }
        }
    }

    async fn publish_blocked_status(&self) -> Result<WorkflowStatus, WorkflowError> {
        let status = self.status();
        let graph_revision = self.graph_revision();
        match &status {
            WorkflowStatus::AwaitingHuman(gate) => {
                self.emit(WorkflowEvent::GateAwaiting {
                    run_id: self.0.run_id.clone(),
                    node_id: gate.node_id.clone(),
                    prompt: gate.prompt.clone(),
                    graph_revision,
                });
            }
            WorkflowStatus::Failed { node_id, message } => {
                self.persist_failure(node_id, message).await?;
                self.emit(WorkflowEvent::NodeFailed {
                    run_id: self.0.run_id.clone(),
                    node_id: node_id.clone(),
                    message: message.clone(),
                    graph_revision,
                });
            }
            WorkflowStatus::Finished { outcome, .. } => {
                self.emit(WorkflowEvent::Finished {
                    run_id: self.0.run_id.clone(),
                    outcome: *outcome,
                    graph_revision,
                });
            }
            _ => {}
        }
        Ok(status)
    }

    fn command_count(&self) -> u64 {
        let state = self.0.state.borrow();
        state
            .trail
            .iter()
            .filter_map(|id| state.history.get(id))
            .map(|artifact| artifact.checks.len() as u64)
            .sum()
    }

    async fn persist_failure(&self, node_id: &str, message: &str) -> Result<(), WorkflowError> {
        use kiana_core::storage::workflow_checkpoint::WorkflowFailure;
        let failure = WorkflowFailure {
            node_id: node_id.to_owned(),
            input_identity: self.0.input_identity.clone(),
            message: kiana_core::redact::redact(message, &[])
                .chars()
                .take(4096)
                .collect(),
        };
        checkpoint_retry::retry(|| {
            Ok(self.0.store.save_failure(&self.0.run_id, failure.clone())?)
        })
        .await
    }

    async fn publish_step(
        &self,
        node_id: &str,
        inputs: &Value,
        evaluation: &Evaluation,
    ) -> Result<(), WorkflowError> {
        checkpoint_retry::retry(|| {
            let mut state = self.0.state.borrow_mut();
            let passed = self.persist(
                &state,
                &state.definition,
                state.revision,
                node_id,
                inputs.clone(),
                evaluation.clone(),
                false,
            )?;
            state.accept(passed);
            Ok(())
        })
        .await
    }

    pub(super) fn prepare_step(
        &self,
        state: &mut State,
    ) -> Result<Option<PreparedStep>, WorkflowError> {
        let Destination::Node(id) = &state.destination else {
            return Ok(None);
        };
        let node = find_node(&state.definition.document.nodes, id)?.clone();
        let context = state.context(&self.0.inputs);
        let inputs = match resolve_inputs(&node, &context) {
            Ok(inputs) => inputs,
            Err(error) => {
                state.failure = Some((node.id, error.to_string()));
                return Ok(None);
            }
        };
        if let NodeKind::HumanGate { prompt } = &node.kind {
            match expression::resolve_string(prompt, &context) {
                Ok(prompt) => {
                    state.gate = Some(GateRequest {
                        node_id: node.id,
                        prompt,
                        inputs,
                        incoming: context["incoming"].clone(),
                    });
                }
                Err(error) => state.failure = Some((node.id, error.to_string())),
            }
            return Ok(None);
        }
        let feedback = state
            .feedback
            .as_ref()
            .filter(|(target, _)| target == &node.id)
            .map(|(_, text)| text.clone());
        state.active = Some(node.id.clone());
        Ok(Some((node, context, inputs, feedback)))
    }
}
