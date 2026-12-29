//! Apply graph edits, replay requests and human decisions at the current cursor.

use super::*;

impl WorkflowRun {
    /// Validates and persists graph edits and returns the new revision.
    pub fn patch_live(&self, edits: &[GraphEdit]) -> Result<u64, WorkflowError> {
        self.require_sync_host()?;
        self.apply_patch(edits)
    }

    pub(super) fn apply_patch(&self, edits: &[GraphEdit]) -> Result<u64, WorkflowError> {
        self.ensure_not_cancelled()?;
        let revision = {
            let mut state = self.0.state.borrow_mut();
            let _journal = if state.active.is_none() {
                let journal = self.0.store.lock_execution(self.id())?;
                journal.check_replay(&state.replay_id)?;
                self.check_graph_revision(state.revision)?;
                if let Destination::Node(node) = &state.destination
                    && self.checkpoint(node)?.is_some()
                {
                    return Err(state_error(
                        "workflow advanced; reopen the run before editing",
                    ));
                }
                Some(journal)
            } else {
                None
            };
            let (candidate, revision, destination) = self.validate_patch(&state, edits)?;
            self.0
                .store
                .save_graph(&self.0.run_id, revision, candidate.as_value())?;
            if state.destination != destination {
                state.failure = None;
            }
            state.definition = candidate;
            state.revision = revision;
            state.destination = destination;
            revision
        };
        self.emit(WorkflowEvent::Patched {
            run_id: self.0.run_id.clone(),
            graph_revision: revision,
        });
        Ok(revision)
    }

    /// Records a human decision for the current gate and updates the run cursor.
    pub fn decide_gate(&self, decision: GateDecision) -> Result<(), WorkflowError> {
        self.require_sync_host()?;
        self.apply_gate_decision(None, decision)
    }

    pub(super) fn apply_gate_decision(
        &self,
        expected: Option<&GateTarget>,
        decision: GateDecision,
    ) -> Result<(), WorkflowError> {
        self.ensure_not_cancelled()?;
        let (gate_node_id, decision_label, revision) = {
            let mut state = self.0.state.borrow_mut();
            if let Some(expected) = expected
                && self.gate_target(&state)? != *expected
            {
                return Err(state_error(
                    "workflow gate changed, refresh and review the current request",
                ));
            }
            let gate = state
                .gate
                .clone()
                .ok_or_else(|| state_error("workflow is not waiting at a gate"))?;
            let (candidate, revision, output, save_graph, label) = match decision {
                GateDecision::ReturnTo { node_id, comment } => {
                    if comment.trim().is_empty() || !state.history.contains_key(&node_id) {
                        return Err(state_error(
                            "returning a gate requires a comment and a passed upstream node",
                        ));
                    }
                    self.replay(&mut state, &node_id, None)?;
                    state.feedback = Some((node_id, comment));
                    let rev = state.revision;
                    drop(state);
                    self.emit(WorkflowEvent::GateDecided {
                        run_id: self.0.run_id.clone(),
                        node_id: gate.node_id,
                        decision: "return_to".to_owned(),
                        graph_revision: rev,
                    });
                    return Ok(());
                }
                GateDecision::PatchAndApprove { edits, output } => {
                    let (candidate, revision, _) = self.validate_patch(&state, &edits)?;
                    (candidate, revision, output, true, "patch_and_approve")
                }
                GateDecision::Approve { output } => (
                    state.definition.clone(),
                    state.revision,
                    output,
                    false,
                    "approve",
                ),
            };
            let journal = self.0.store.lock_execution(self.id())?;
            journal.check_replay(&state.replay_id)?;
            self.check_graph_revision(state.revision)?;
            if self.checkpoint(&gate.node_id)?.is_some() {
                return Err(state_error(
                    "workflow gate is already decided; reopen the run",
                ));
            }
            let node = find_node(&candidate.document.nodes, &gate.node_id)?;
            let output = check_schema(&node.output_schema, output.unwrap_or(gate.incoming))
                .map_err(|message| state_error(format!("gate output: {message}")))?;
            let passed = self.persist(
                &state,
                &candidate,
                revision,
                &gate.node_id,
                gate.inputs,
                Evaluation {
                    output,
                    reviews: Vec::new(),
                    checks: Vec::new(),
                    choice: Choice::Next,
                },
                save_graph,
            )?;
            state.definition = candidate;
            state.revision = revision;
            state.gate = None;
            state.accept(passed);
            (gate.node_id, label, revision)
        };
        self.emit(WorkflowEvent::GateDecided {
            run_id: self.0.run_id.clone(),
            node_id: gate_node_id,
            decision: decision_label.to_owned(),
            graph_revision: revision,
        });
        Ok(())
    }

    /// Invalidate the named node and its descendants as a single durable update.
    /// Only a passed node or the current node may be replayed.
    pub fn replay_node(&self, node_id: &str) -> Result<(), WorkflowError> {
        self.require_sync_host()?;
        self.apply_replay(node_id, None)
    }

    pub(super) fn apply_replay(
        &self,
        node_id: &str,
        expected_pause: Option<&str>,
    ) -> Result<(), WorkflowError> {
        self.ensure_not_cancelled()?;
        let rev = {
            let mut state = self.0.state.borrow_mut();
            self.replay(&mut state, node_id, expected_pause)?;
            state.revision
        };
        self.emit(WorkflowEvent::Replayed {
            run_id: self.0.run_id.clone(),
            node_id: node_id.to_owned(),
            graph_revision: rev,
        });
        Ok(())
    }

    fn validate_patch(
        &self,
        state: &State,
        edits: &[GraphEdit],
    ) -> Result<(WorkflowDefinition, u64, Destination), WorkflowError> {
        if self.0.pending.borrow().is_some() {
            return Err(state_error(
                "save the pending result before editing the graph",
            ));
        }
        let mut protected = state
            .trail
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        protected.extend(state.active.as_deref());
        protected.extend(state.gate.as_ref().map(|gate| gate.node_id.as_str()));
        let recovery = self.0.store.load_execution(self.id(), &state.replay_id)?;
        let unresolved = recovery.as_ref().filter(|record| {
            state.destination == Destination::Node(record.node_id.clone())
                && !matches!(
                    record.state,
                    ExecutionState::Failed {
                        dispatched: false,
                        ..
                    }
                )
        });
        protected.extend(unresolved.map(|record| record.node_id.as_str()));
        let candidate = patch::apply(&state.definition, edits, &self.0.allowed_scope, &protected)?;
        if state
            .trail
            .first()
            .is_some_and(|id| id != &candidate.document.entry)
        {
            return Err(state_error("patch changes the entry after it has run"));
        }
        for edge in state.trail.windows(2) {
            let passed = find_node(&candidate.document.nodes, &edge[0])?;
            if state.history[&edge[0]].choice.destination(passed)?
                != Destination::Node(edge[1].clone())
            {
                return Err(state_error("patch reroutes an edge that has already run"));
            }
        }
        let destination = state.successor(&candidate)?;
        if let Some(active) = state
            .active
            .as_ref()
            .or_else(|| state.gate.as_ref().map(|gate| &gate.node_id))
            .or_else(|| unresolved.map(|record| &record.node_id))
            && destination != Destination::Node(active.clone())
        {
            return Err(state_error("patch reroutes the running or waiting node"));
        }
        let revision = state
            .revision
            .checked_add(1)
            .ok_or_else(|| state_error("graph_revision overflow"))?;
        Ok((candidate, revision, destination))
    }
}
