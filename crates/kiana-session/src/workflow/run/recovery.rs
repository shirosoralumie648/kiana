//! Reconcile the committed cursor and publish an existing outcome without dispatch.

use super::*;
use crate::workflow::AgentRecovery;

impl WorkflowRun {
    pub(super) async fn recover_at_cursor(
        &self,
        journal: &ExecutionJournal,
        node_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<ExecutionRecord>, WorkflowError> {
        let pending = self.0.pending.borrow().clone();
        let saved = match pending {
            Some(record) => Some(record),
            None => self
                .0
                .store
                .load_execution(self.id(), &self.0.state.borrow().replay_id)?,
        };
        let Some(mut record) = saved.filter(|record| record.node_id == node_id) else {
            return Ok(None);
        };
        project_execution(
            &mut self.0.state.borrow_mut(),
            &self.0.input_identity,
            &record,
        )?;
        if matches!(
            record.state,
            ExecutionState::Dispatched
                | ExecutionState::Failed {
                    dispatched: true,
                    ..
                }
        ) && !cancel.is_cancelled()
            && !self.0.cancel.is_cancelled()
        {
            self.recover_agent_result(journal, &mut record, cancel)
                .await?;
        }
        Ok(Some(record))
    }

    pub(super) fn completed_record(
        &self,
        node_id: &str,
        inputs: Value,
        evaluation: Evaluation,
    ) -> Result<ExecutionState, WorkflowError> {
        let state = self.0.state.borrow();
        let passed = self.passed_step(&state, &state.definition, node_id, inputs, evaluation)?;
        Ok(ExecutionState::Completed {
            graph_revision: state.revision,
            artifact: serde_json::to_value(&passed.artifact)
                .map_err(|error| state_error(error.to_string()))?,
            storage_error: None,
        })
    }

    pub(super) fn check_graph_revision(&self, revision: u64) -> Result<(), WorkflowError> {
        if self
            .0
            .store
            .load_graph(self.id())?
            .is_some_and(|snapshot| snapshot.graph_revision > revision)
        {
            return Err(state_error(
                "workflow graph changed; reopen the run before continuing",
            ));
        }
        Ok(())
    }

    /// Recheck the committed cursor under the same lease used for dispatch and replay.
    pub(super) fn refresh_cursor(
        &self,
        journal: &ExecutionJournal,
    ) -> Result<Option<String>, WorkflowError> {
        let mut state = self.0.state.borrow_mut();
        journal.check_replay(&state.replay_id)?;
        self.check_graph_revision(state.revision)?;
        let Destination::Node(node_id) = &state.destination else {
            return Ok(None);
        };
        let node_id = node_id.clone();
        let Some(checkpoint) = self.checkpoint(&node_id)? else {
            return Ok(Some(node_id));
        };
        let passed = self.decode_step(
            &state,
            node_id,
            (checkpoint.graph_revision, &checkpoint.artifact),
        )?;
        state.failure = None;
        state.accept(passed);
        *self.0.pending.borrow_mut() = None;
        Ok(None)
    }

    fn decode_step(
        &self,
        state: &State,
        node_id: String,
        checkpoint: (u64, &Value),
    ) -> Result<PassedStep, WorkflowError> {
        let artifact = decode_artifact(
            &state.definition,
            state.revision,
            &self.0.input_identity,
            &node_id,
            state.trail.last().map(String::as_str),
            checkpoint,
        )?;
        let destination = artifact
            .choice
            .destination(find_node(&state.definition.document.nodes, &node_id)?)?;
        Ok(PassedStep {
            node_id,
            destination,
            artifact,
        })
    }

    async fn recover_agent_result(
        &self,
        journal: &ExecutionJournal,
        record: &mut ExecutionRecord,
        cancel: &CancellationToken,
    ) -> Result<(), WorkflowError> {
        {
            let state = self.0.state.borrow();
            let node = find_node(&state.definition.document.nodes, &record.node_id)?;
            if !matches!(node.kind, NodeKind::Agent(_)) {
                return Ok(());
            }
        }
        self.authorize().await?;
        let recovery = tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            () = self.0.cancel.cancelled() => return Ok(()),
            result = self.0.host.recover_agent(self.id(), &record.node_id, &record.operation_id) => result,
        };
        let recovery = match recovery {
            Ok(recovery) => recovery,
            Err(message) => {
                let lookup = kiana_core::redact::redact(&message, &[]);
                if let Some((_, failure)) = self.0.state.borrow_mut().failure.as_mut() {
                    failure.push_str("; operation lookup failed: ");
                    failure.push_str(&lookup.chars().take(4096).collect::<String>());
                }
                return Ok(());
            }
        };
        match recovery {
            AgentRecovery::Unknown => {}
            AgentRecovery::NotDispatched | AgentRecovery::ReadOnly => {
                journal.save(&ExecutionRecord {
                    state: ExecutionState::Prepared,
                    ..record.clone()
                })?;
                record.state = ExecutionState::Prepared;
                self.0.state.borrow_mut().failure = None;
            }
            AgentRecovery::Completed(output) => {
                let (output, inputs) = {
                    let state = self.0.state.borrow();
                    let node = find_node(&state.definition.document.nodes, &record.node_id)?;
                    let Ok(output) = check_schema(&node.output_schema, output) else {
                        // A terminal worker can have an invalid result after exhausting
                        // its live retries. Preserve the existing failure and replay guard.
                        return Ok(());
                    };
                    let inputs = resolve_inputs(node, &state.context(&self.0.inputs))?;
                    (output, inputs)
                };
                record.state = self.completed_record(
                    &record.node_id,
                    inputs,
                    Evaluation {
                        output,
                        reviews: Vec::new(),
                        checks: Vec::new(),
                        choice: Choice::Next,
                    },
                )?;
            }
        }
        Ok(())
    }

    pub(super) async fn publish_record(
        &self,
        journal: &ExecutionJournal,
        record: &mut ExecutionRecord,
    ) -> Result<(), WorkflowError> {
        *self.0.pending.borrow_mut() = Some(record.clone());
        if let Err(error) = journal.save(record) {
            kiana_core::tracing::warn!(%error, "could not persist workflow result before publishing");
        }
        let ExecutionState::Completed {
            graph_revision,
            artifact,
            storage_error,
        } = &mut record.state
        else {
            return Err(state_error(
                "workflow result is missing from the recovery record",
            ));
        };
        let passed = self.decode_step(
            &self.0.state.borrow(),
            record.node_id.clone(),
            (*graph_revision, artifact),
        )?;
        let saved = checkpoint_retry::retry(|| {
            Ok(self
                .0
                .store
                .save(self.id(), &record.node_id, *graph_revision, artifact)?)
        })
        .await;
        match saved {
            Ok(_) => {
                let mut state = self.0.state.borrow_mut();
                state.failure = None;
                state.accept(passed);
                *self.0.pending.borrow_mut() = None;
                Ok(())
            }
            Err(error) => {
                storage_error.get_or_insert_with(|| stored_detail(&error));
                *self.0.pending.borrow_mut() = Some(record.clone());
                project_execution(
                    &mut self.0.state.borrow_mut(),
                    &self.0.input_identity,
                    record,
                )?;
                if let Err(journal_error) = journal.save(record) {
                    kiana_core::tracing::warn!(%journal_error, "could not persist workflow publication error");
                }
                Err(error)
            }
        }
    }

    pub(super) fn passed_step(
        &self,
        state: &State,
        definition: &WorkflowDefinition,
        node_id: &str,
        inputs: Value,
        evaluation: Evaluation,
    ) -> Result<PassedStep, WorkflowError> {
        let node = find_node(&definition.document.nodes, node_id)?;
        let destination = evaluation.choice.destination(node)?;
        let artifact = Artifact {
            config_identity: patch::execution_digest(definition, node_id)?,
            input_identity: self.0.input_identity.clone(),
            previous: state.trail.last().cloned(),
            inputs,
            output: evaluation.output,
            reviews: evaluation.reviews,
            checks: evaluation.checks,
            choice: evaluation.choice,
        };
        Ok(PassedStep {
            node_id: node_id.to_owned(),
            destination,
            artifact,
        })
    }
}

pub(super) const LEGACY_RESERVATION: &str =
    "Node reserved for dispatch. Inspect the recovery record before explicit replay.";

pub(super) fn stored_detail(error: &WorkflowError) -> String {
    kiana_core::redact::redact(&error.to_string(), &[])
        .chars()
        .take(4096)
        .collect()
}

pub(super) fn reconciliation_message(operation_id: &str) -> String {
    format!(
        "Operation {operation_id} may have caused external effects; reconcile before explicit replay"
    )
}

pub(super) fn project_execution(
    state: &mut State,
    input_identity: &str,
    record: &ExecutionRecord,
) -> Result<(), WorkflowError> {
    if state.destination != Destination::Node(record.node_id.clone()) {
        return Ok(());
    }
    if record.input_identity != input_identity
        || (!matches!(
            record.state,
            ExecutionState::Failed {
                dispatched: false,
                ..
            }
        ) && record.config_identity
            != patch::execution_digest(&state.definition, &record.node_id)?)
    {
        return Err(state_error("workflow execution context changed"));
    }
    let message = match &record.state {
        ExecutionState::Prepared => {
            if state.failure.as_ref().is_some_and(|(_, message)| {
                message == LEGACY_RESERVATION || message == CANCELLED_MESSAGE
            }) {
                state.failure = None;
            }
            return Ok(());
        }
        ExecutionState::Dispatched => reconciliation_message(&record.operation_id),
        ExecutionState::Failed { message, .. } => message.clone(),
        ExecutionState::Completed { storage_error, .. } => storage_error
            .clone()
            .unwrap_or_else(|| "Node result is available to save on resume.".into()),
    };
    state.failure = Some((record.node_id.clone(), message));
    Ok(())
}
