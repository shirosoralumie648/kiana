//! Local workflow lifecycle, human gate decisions and checkpoint replay.

mod checkpoint_retry;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::rc::Rc;

use kiana_core::storage::workflow_checkpoint::{WorkflowCheckpoint, WorkflowCheckpointStore};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    GraphEdit, Outcome, WorkflowDefinition, WorkflowError,
    definition::{Node, NodeKind},
    execute::{Choice, Destination, Evaluation, Executor, resolve_inputs},
    expression,
    graph::{descendants, find_node},
    host::{CANCEL_DRAIN_TIMEOUT, CANCELLED_MESSAGE, WorkflowHost, check_schema},
    patch,
    run_state::{Artifact, PassedStep, State, decode_artifact, state_error},
};

/// Inputs and prompt presented when a workflow requires a human decision.
#[derive(Debug, Clone, PartialEq)]
pub struct GateRequest {
    pub node_id: String,
    pub prompt: String,
    pub inputs: Value,
    pub incoming: Value,
}

/// Approve a human gate, return to a previous node, or edit the graph and approve.
#[derive(Debug, Clone)]
pub enum GateDecision {
    Approve {
        output: Option<Value>,
    },
    ReturnTo {
        node_id: String,
        comment: String,
    },
    PatchAndApprove {
        edits: Vec<GraphEdit>,
        output: Option<Value>,
    },
}

/// Current state of a workflow execution cursor.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkflowStatus {
    Ready,
    Running { node_id: String },
    Paused,
    AwaitingHuman(GateRequest),
    Failed { node_id: String, message: String },
    Finished { outcome: Outcome, output: Value },
}

/// A workflow run owned by one LocalSet. Clones share the same execution
/// cursor and can issue control operations while a node is running.
#[derive(Clone)]
pub struct WorkflowRun(Rc<Runtime>);

pub(crate) struct WeakWorkflowRun(std::rc::Weak<Runtime>);

impl WeakWorkflowRun {
    pub(crate) fn upgrade(&self) -> Option<WorkflowRun> {
        self.0.upgrade().map(WorkflowRun)
    }
}

struct Runtime {
    run_id: String,
    inputs: Value,
    input_identity: String,
    allowed_scope: Vec<String>,
    store: WorkflowCheckpointStore,
    host: Rc<dyn WorkflowHost>,
    cancel: CancellationToken,
    state: RefCell<State>,
    lease: RefCell<Option<File>>,
}

impl WorkflowRun {
    /// Opens a run at revision one and restores newer checkpoints when they exist.
    pub fn new(
        definition: WorkflowDefinition,
        run_id: impl Into<String>,
        inputs: Value,
        allowed_scope: Vec<String>,
        store: WorkflowCheckpointStore,
        host: Rc<dyn WorkflowHost>,
    ) -> Result<Self, WorkflowError> {
        Self::restore(definition, 1, run_id, inputs, allowed_scope, store, host)
    }

    /// Reconstruct the run cursor from verified checkpoints using the latest persisted
    /// graph snapshot (if newer than `graph_revision`) or the caller's definition.
    pub fn restore(
        mut definition: WorkflowDefinition,
        mut graph_revision: u64,
        run_id: impl Into<String>,
        inputs: Value,
        allowed_scope: Vec<String>,
        store: WorkflowCheckpointStore,
        host: Rc<dyn WorkflowHost>,
    ) -> Result<Self, WorkflowError> {
        if graph_revision == 0 {
            return Err(state_error("graph_revision starts at 1"));
        }
        if check_schema(&definition.document.inputs, inputs.clone()).is_err() {
            return Err(state_error(
                "workflow inputs do not match the declared schema",
            ));
        }
        patch::validate_allowed_scopes(&definition.document.nodes, &allowed_scope)?;
        let run_id = run_id.into();
        if let Some(saved_graph) = store.load_graph(&run_id)?
            && saved_graph.graph_revision > graph_revision
        {
            let persisted = WorkflowDefinition::from_value(saved_graph.definition)?;
            if persisted.id() != definition.id() {
                return Err(state_error(
                    "persisted workflow graph id does not match the requested workflow",
                ));
            }
            if check_schema(&persisted.document.inputs, inputs.clone()).is_err() {
                return Err(state_error(
                    "workflow inputs do not match the persisted graph schema",
                ));
            }
            patch::validate_allowed_scopes(&persisted.document.nodes, &allowed_scope)?;
            definition = persisted;
            graph_revision = saved_graph.graph_revision;
        }
        let saved = store.load_run(&run_id)?;
        let input_identity = patch::digest(&json!({
            "workflow_id": definition.id(), "inputs": inputs, "allowed_scope": allowed_scope,
        }));
        let state = State::restore(definition, graph_revision, &input_identity, saved)?;
        Ok(Self(Rc::new(Runtime {
            run_id,
            inputs,
            input_identity,
            allowed_scope,
            store,
            host,
            cancel: CancellationToken::new(),
            state: RefCell::new(state),
            lease: RefCell::new(None),
        })))
    }

    /// Returns the stable run identifier used to key persisted checkpoints.
    pub fn id(&self) -> &str {
        &self.0.run_id
    }

    pub(crate) fn hold_lease(&self, lease: File) {
        *self.0.lease.borrow_mut() = Some(lease);
    }

    pub(crate) fn downgrade(&self) -> WeakWorkflowRun {
        WeakWorkflowRun(Rc::downgrade(&self.0))
    }

    pub(crate) fn allowed_scope(&self) -> &[String] {
        &self.0.allowed_scope
    }

    /// Restore the current human gate, when possible, without dispatching a node.
    pub(crate) fn inspect_status(&self) -> Result<WorkflowStatus, WorkflowError> {
        let mut state = self.0.state.borrow_mut();
        if state.status() == WorkflowStatus::Ready
            && let Destination::Node(id) = &state.destination
            && matches!(
                find_node(&state.definition.document.nodes, id)?.kind,
                NodeKind::HumanGate { .. }
            )
        {
            self.prepare_step(&mut state)?;
        }
        Ok(state.status())
    }

    /// Returns the current graph definition, including accepted live edits.
    pub fn definition(&self) -> WorkflowDefinition {
        self.0.state.borrow().definition.clone()
    }

    /// Returns the revision of the current graph.
    pub fn graph_revision(&self) -> u64 {
        self.0.state.borrow().revision
    }

    /// Returns the workflow state without running any nodes.
    pub fn status(&self) -> WorkflowStatus {
        self.0.state.borrow().status()
    }

    /// Loads the saved checkpoint for one node in this run.
    pub fn checkpoint(&self, node_id: &str) -> Result<Option<WorkflowCheckpoint>, WorkflowError> {
        Ok(self.0.store.load(&self.0.run_id, node_id)?)
    }

    /// Prevents downstream execution at the next scheduling boundary.
    pub fn pause_downstream(&self) {
        self.0.state.borrow_mut().paused = true;
    }

    /// Allows downstream execution to continue after a pause.
    pub fn resume_downstream(&self) {
        self.0.state.borrow_mut().paused = false;
    }

    /// Cancels this workflow run and any in-flight node execution.
    pub fn cancel(&self) {
        self.0.cancel.cancel();
    }

    /// Returns a clone of this run's cancellation token for observing or propagating cancellation.
    pub fn cancellation_token(&self) -> CancellationToken {
        self.0.cancel.clone()
    }

    /// Validates and persists graph edits and returns the new revision.
    pub fn patch_live(&self, edits: &[GraphEdit]) -> Result<u64, WorkflowError> {
        self.ensure_not_cancelled()?;
        let mut state = self.0.state.borrow_mut();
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
        Ok(revision)
    }

    /// Records a human decision for the current gate and updates the run cursor.
    pub fn decide_gate(&self, decision: GateDecision) -> Result<(), WorkflowError> {
        self.ensure_not_cancelled()?;
        let mut state = self.0.state.borrow_mut();
        let gate = state
            .gate
            .clone()
            .ok_or_else(|| state_error("workflow is not waiting at a gate"))?;
        let (candidate, revision, output, save_graph) = match decision {
            GateDecision::ReturnTo { node_id, comment } => {
                if comment.trim().is_empty() || !state.history.contains_key(&node_id) {
                    return Err(state_error(
                        "returning a gate requires a comment and a passed upstream node",
                    ));
                }
                self.replay(&mut state, &node_id)?;
                state.feedback = Some((node_id, comment));
                return Ok(());
            }
            GateDecision::PatchAndApprove { edits, output } => {
                let (candidate, revision, _) = self.validate_patch(&state, &edits)?;
                (candidate, revision, output, true)
            }
            GateDecision::Approve { output } => {
                (state.definition.clone(), state.revision, output, false)
            }
        };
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
                choice: Choice::Next,
            },
            save_graph,
        )?;
        state.definition = candidate;
        state.revision = revision;
        state.gate = None;
        state.accept(passed);
        Ok(())
    }

    /// Invalidate the named node and its descendants as a single durable update.
    /// Only a passed node or the current node may be replayed.
    pub fn replay_node(&self, node_id: &str) -> Result<(), WorkflowError> {
        self.ensure_not_cancelled()?;
        self.replay(&mut self.0.state.borrow_mut(), node_id)
    }

    fn ensure_not_cancelled(&self) -> Result<(), WorkflowError> {
        if self.0.cancel.is_cancelled() {
            return Err(state_error(CANCELLED_MESSAGE));
        }
        Ok(())
    }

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
                return Ok(self.status());
            };
            let guard = ActiveStep(&self.0.state);
            let step_cancel = self.0.cancel.child_token();
            let _step_guard = step_cancel.clone().drop_guard();
            let executor = Executor {
                host: self.0.host.as_ref(),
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
            let completed = {
                let mut state = self.0.state.borrow_mut();
                match result {
                    _ if cancel.is_cancelled() || self.0.cancel.is_cancelled() => {
                        state.failure = Some((node.id, CANCELLED_MESSAGE.into()));
                        None
                    }
                    Ok(evaluation) => Some((node.id, evaluation)),
                    Err(error) => {
                        state.failure = Some((node.id, error.to_string()));
                        None
                    }
                }
            };
            if let Some((node_id, evaluation)) = completed {
                self.publish_step(&node_id, &inputs, &evaluation).await?;
            }
            drop(guard);
        }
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

    fn prepare_step(&self, state: &mut State) -> Result<Option<PreparedStep>, WorkflowError> {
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

    fn replay(&self, state: &mut State, node_id: &str) -> Result<(), WorkflowError> {
        if state.active.is_some() {
            return Err(state_error(
                "pause downstream and wait for the active node before replaying",
            ));
        }
        let position = state.trail.iter().position(|id| id == node_id);
        if position.is_none() && state.destination != Destination::Node(node_id.to_owned()) {
            return Err(state_error("replay target has not been reached"));
        }
        let ids = descendants(&state.definition.document.nodes, node_id)?;
        let keep = position.unwrap_or(state.trail.len());
        let saved = self.0.store.load_run(&self.0.run_id)?;
        let mut passed = BTreeMap::new();
        for id in &state.trail[..keep] {
            let checkpoint = saved
                .get(id)
                .ok_or_else(|| state_error(format!("missing upstream checkpoint `{id}`")))?;
            let artifact = decode_artifact(
                &state.definition,
                state.revision,
                &self.0.input_identity,
                id,
                state
                    .history
                    .get(id)
                    .and_then(|previous| previous.previous.as_deref()),
                checkpoint,
            )?;
            passed.insert(id.clone(), artifact);
        }
        self.0.store.invalidate(&self.0.run_id, &ids)?;
        state.trail.truncate(keep);
        state.history = passed;
        state.destination = Destination::Node(node_id.to_owned());
        state.failure = None;
        state.gate = None;
        state.feedback = None;
        Ok(())
    }

    fn validate_patch(
        &self,
        state: &State,
        edits: &[GraphEdit],
    ) -> Result<(WorkflowDefinition, u64, Destination), WorkflowError> {
        let mut protected = state
            .trail
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        protected.extend(state.active.as_deref());
        protected.extend(state.gate.as_ref().map(|gate| gate.node_id.as_str()));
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

    #[allow(clippy::too_many_arguments)]
    fn persist(
        &self,
        state: &State,
        definition: &WorkflowDefinition,
        revision: u64,
        node_id: &str,
        inputs: Value,
        evaluation: Evaluation,
        save_graph: bool,
    ) -> Result<PassedStep, WorkflowError> {
        let node = find_node(&definition.document.nodes, node_id)?;
        let destination = evaluation.choice.destination(node)?;
        let artifact = Artifact {
            config_identity: patch::execution_digest(definition, node_id)?,
            input_identity: self.0.input_identity.clone(),
            previous: state.trail.last().cloned(),
            inputs,
            output: evaluation.output,
            choice: evaluation.choice,
        };
        let payload =
            serde_json::to_value(&artifact).map_err(|error| state_error(error.to_string()))?;
        if save_graph {
            self.0.store.save_with_graph(
                &self.0.run_id,
                node_id,
                revision,
                &payload,
                definition.as_value(),
            )?;
        } else {
            self.0
                .store
                .save(&self.0.run_id, node_id, revision, &payload)?;
        }
        Ok(PassedStep {
            node_id: node_id.to_owned(),
            destination,
            artifact,
        })
    }
}

type PreparedStep = (Node, Map<String, Value>, Value, Option<String>);

struct ActiveStep<'a>(&'a RefCell<State>);

impl Drop for ActiveStep<'_> {
    fn drop(&mut self) {
        self.0.borrow_mut().active = None;
    }
}

#[cfg(test)]
#[path = "run/contention_test.rs"]
mod contention_test;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{AgentInvocation, CommandInvocation, CommandOutput};
    use std::cell::Cell;

    #[derive(Default)]
    pub(super) struct TestHost {
        saw_cancel: Cell<bool>,
    }

    #[async_trait::async_trait(?Send)]
    impl WorkflowHost for TestHost {
        async fn agent(&self, inv: AgentInvocation) -> Result<Value, String> {
            Ok(json!({ "role": inv.role }))
        }
        async fn command(&self, _: CommandInvocation) -> Result<CommandOutput, String> {
            unreachable!()
        }
        async fn command_with_cancel(
            &self,
            _: CommandInvocation,
            cancel: &CancellationToken,
        ) -> Result<CommandOutput, String> {
            cancel.cancelled().await;
            self.saw_cancel.set(true);
            Err(CANCELLED_MESSAGE.into())
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn patch_live_and_patch_and_approve_survive_reload() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkflowCheckpointStore::new(dir.path());
        let host = Rc::new(TestHost::default());
        let base = WorkflowDefinition::from_yaml(
            "schema_version: 1\nid: durable-patch\nentry: first\nnodes:\n  - {id: first, type: agent, role: scout, next: gate}\n  - {id: gate, type: human_gate, prompt: \"ok?\", next: tail}\n  - {id: tail, type: agent, role: builder}\n",
        )
        .unwrap();
        let run = WorkflowRun::new(
            base.clone(),
            "r1",
            Value::Null,
            vec![],
            store.clone(),
            host.clone(),
        )
        .unwrap();
        assert!(matches!(
            run.run_until_blocked().await.unwrap(),
            WorkflowStatus::AwaitingHuman(_)
        ));
        let rev = run
            .patch_live(&[GraphEdit::InsertAfter {
                after: "gate".into(),
                node: json!({"id": "audit", "type": "agent", "role": "reviewer"}),
            }])
            .unwrap();
        assert_eq!(rev, 2);
        // Reload from original base definition at revision 1: patched DAG + rev 2 must restore.
        let reloaded = WorkflowRun::new(
            base.clone(),
            "r1",
            Value::Null,
            vec![],
            store.clone(),
            host.clone(),
        )
        .unwrap();
        assert_eq!(reloaded.graph_revision(), 2);
        assert!(
            reloaded.definition().as_value()["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["id"] == "audit")
        );
        assert!(matches!(
            reloaded.run_until_blocked().await.unwrap(),
            WorkflowStatus::AwaitingHuman(_)
        ));
        reloaded
            .decide_gate(GateDecision::PatchAndApprove {
                edits: vec![GraphEdit::Remove {
                    node_id: "tail".into(),
                }],
                output: Some(json!({"approved": true})),
            })
            .unwrap();
        let reloaded2 = WorkflowRun::new(base, "r1", Value::Null, vec![], store, host).unwrap();
        assert_eq!(reloaded2.graph_revision(), 3);
        assert!(matches!(
            reloaded2.run_until_blocked().await.unwrap(),
            WorkflowStatus::Finished { outcome: Outcome::Passed, output } if output == json!({"role": "reviewer"})
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancellation_token_propagates_to_command_host() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkflowCheckpointStore::new(dir.path());
        let host = Rc::new(TestHost::default());
        let def = WorkflowDefinition::from_yaml(
            "schema_version: 1\nid: cancel-wf\nentry: cmd\nnodes:\n  - {id: cmd, type: command, argv: [echo, hi]}\n",
        )
        .unwrap();
        let run =
            WorkflowRun::new(def, "r-cancel", Value::Null, vec![], store, host.clone()).unwrap();
        let token = CancellationToken::new();
        let trigger = token.clone();
        let (status, ()) = tokio::join!(run.run_until_blocked_with_cancel(&token), async move {
            tokio::task::yield_now().await;
            trigger.cancel();
        });
        assert!(host.saw_cancel.get());
        assert!(matches!(
            status.unwrap(),
            WorkflowStatus::Failed { node_id, message } if node_id == "cmd" && message.contains("cancelled")
        ));
    }
}
