//! Advance through workflow nodes and durably publish results, gates and failures.

use super::recovery::{LEGACY_RESERVATION, reconciliation_message, stored_detail};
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
            self.0.state.borrow_mut().paused = self.0.store.pause_id(self.id())?.is_some();
            if matches!(
                self.status(),
                WorkflowStatus::Running { .. }
                    | WorkflowStatus::AwaitingHuman(_)
                    | WorkflowStatus::Finished { .. }
            ) {
                return Ok(self.status());
            }
            let journal = self.0.store.lock_execution(self.id())?;
            let Some(node_id) = self.refresh_cursor(&journal)? else {
                continue;
            };
            let mut record = self.recover_at_cursor(&journal, &node_id, cancel).await?;
            if let Some(record) = record.as_mut()
                && matches!(record.state, ExecutionState::Completed { .. })
            {
                self.0.state.borrow_mut().active = Some(node_id.clone());
                let guard = ActiveStep(&self.0.state);
                self.publish_record(&journal, record).await?;
                drop(guard);
                self.emit_completed(node_id);
                continue;
            }
            if self.status() != WorkflowStatus::Ready {
                return Ok(self.status());
            }
            if self.is_cancelled(cancel) {
                self.0.state.borrow_mut().failure = Some((node_id, CANCELLED_MESSAGE.into()));
                return Ok(self.status());
            }
            self.authorize().await?;
            if self.status() != WorkflowStatus::Ready || self.is_cancelled(cancel) {
                continue;
            }
            let step = self.prepare_step(&mut self.0.state.borrow_mut())?;
            let Some(step) = step else {
                return self.publish_blocked_status().await;
            };
            let prepared_id = record.map(|record| record.operation_id);
            if !self
                .execute_step(&journal, step, prepared_id, cancel)
                .await?
            {
                return Ok(self.status());
            }
        }
    }

    async fn execute_step(
        &self,
        journal: &ExecutionJournal,
        step: PreparedStep,
        prepared_id: Option<String>,
        cancel: &CancellationToken,
    ) -> Result<bool, WorkflowError> {
        let (node, _, inputs, _) = &step;
        let guard = ActiveStep(&self.0.state);
        let mut record = ExecutionRecord {
            replay_id: self.0.state.borrow().replay_id.clone(),
            node_id: node.id.clone(),
            input_identity: self.0.input_identity.clone(),
            config_identity: patch::execution_digest(&self.0.state.borrow().definition, &node.id)?,
            operation_id: prepared_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            state: ExecutionState::Prepared,
        };
        journal.save(&record)?;
        checkpoint_retry::retry(|| Ok(journal.reserve(&record, LEGACY_RESERVATION)?)).await?;
        // Contention may have delayed dispatch while authorization changed.
        // The journal remains Prepared if this check fails or is dropped.
        self.authorize().await?;
        if self.is_cancelled(cancel) {
            self.0.state.borrow_mut().failure = Some((node.id.clone(), CANCELLED_MESSAGE.into()));
            return Ok(false);
        }
        let dispatched = std::cell::Cell::new(false);
        let begin_dispatch = || {
            if !dispatched.get() {
                let mut started = record.clone();
                started.state = ExecutionState::Dispatched;
                journal.save(&started)?;
                dispatched.set(true);
            }
            Ok(())
        };
        match journal.begin_step(&record).map_err(WorkflowError::from) {
            Ok(()) => {}
            Err(WorkflowError::Checkpoint(
                kiana_core::storage::workflow_checkpoint::WorkflowCheckpointError::Paused(_),
            )) => {
                self.0.state.borrow_mut().paused = true;
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
        let english = self.0.host.workflow_uses_english();
        let (result, may_write) = super::super::host::capture_effects(
            english,
            self.dispatch_step(&step, &record.operation_id, cancel, &begin_dispatch),
        )
        .await;
        match result {
            Ok(evaluation) => {
                record.state = self.completed_record(&node.id, inputs.clone(), evaluation)?;
                self.publish_record(journal, &mut record).await?;
                drop(guard);
                self.emit_completed(node.id.clone());
                Ok(true)
            }
            Err(error) => {
                let detail = stored_detail(&error);
                let message = if dispatched.get() && may_write {
                    let guidance = if english {
                        reconciliation_message(&record.operation_id)
                    } else {
                        format!(
                            "操作 {} 可能已产生外部影响，请核对后再显式重跑",
                            record.operation_id
                        )
                    };
                    format!("{detail}; {guidance}")
                } else {
                    detail
                };
                record.state = ExecutionState::Failed {
                    message: message.clone(),
                    dispatched: dispatched.get(),
                };
                self.0.state.borrow_mut().failure = Some((node.id.clone(), message.clone()));
                journal.save(&record)?;
                drop(guard);
                self.emit(WorkflowEvent::NodeFailed {
                    run_id: self.id().into(),
                    node_id: node.id.clone(),
                    message,
                    graph_revision: self.graph_revision(),
                });
                Ok(false)
            }
        }
    }

    async fn dispatch_step(
        &self,
        step: &PreparedStep,
        operation_id: &str,
        cancel: &CancellationToken,
        begin_dispatch: &dyn Fn() -> Result<(), WorkflowError>,
    ) -> Result<Evaluation, WorkflowError> {
        let (node, context, inputs, feedback) = step;
        self.emit(WorkflowEvent::NodeStarted {
            run_id: self.id().into(),
            node_id: node.id.clone(),
            graph_revision: self.graph_revision(),
        });
        if self.is_cancelled(cancel) {
            return Err(crate::workflow::execute::failure(node, CANCELLED_MESSAGE));
        }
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
            begin_dispatch,
        };
        let step_fut = crate::workflow::host::with_operation_id(
            operation_id,
            executor.execute(node, inputs, context),
        );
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
    }

    fn is_cancelled(&self, cancel: &CancellationToken) -> bool {
        cancel.is_cancelled() || self.0.cancel.is_cancelled()
    }

    fn emit_completed(&self, node_id: String) {
        let graph_revision = self.graph_revision();
        self.emit(WorkflowEvent::NodeCompleted {
            run_id: self.id().into(),
            node_id,
            graph_revision,
        });
        if let WorkflowStatus::Finished { outcome, .. } = self.status() {
            self.emit(WorkflowEvent::Finished {
                run_id: self.id().into(),
                outcome,
                graph_revision,
            });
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
