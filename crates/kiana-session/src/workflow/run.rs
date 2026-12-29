//! Local workflow lifecycle, human gate decisions and checkpoint replay.

mod checkpoint_retry;

use crate::work_engine::storage::WorkLease;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use kiana_core::storage::workflow_checkpoint::{
    ExecutionJournal, ExecutionRecord, ExecutionState, WorkflowCheckpoint, WorkflowCheckpointStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast;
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

/// Identifies a specific approval, including replays of the same graph node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateTarget {
    pub run_id: String,
    pub node_id: String,
    pub graph_revision: u64,
    pub replay_id: String,
}

/// A read-only view of the effective graph, cursor and restored checkpoints.
pub struct WorkflowSnapshot {
    pub definition: WorkflowDefinition,
    pub graph_revision: u64,
    pub status: WorkflowStatus,
    pub completed: Vec<String>,
    pub reviews: Vec<super::FleetReview>,
    pub gate_target: Option<GateTarget>,
    pub pause_id: Option<String>,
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

/// Live state-transition event emitted by [`WorkflowRun`] on node, gate, patch, and lifecycle updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkflowEvent {
    NodeStarted {
        run_id: String,
        node_id: String,
        graph_revision: u64,
    },
    NodeCompleted {
        run_id: String,
        node_id: String,
        graph_revision: u64,
    },
    NodeFailed {
        run_id: String,
        node_id: String,
        message: String,
        graph_revision: u64,
    },
    GateAwaiting {
        run_id: String,
        node_id: String,
        prompt: String,
        graph_revision: u64,
    },
    GateDecided {
        run_id: String,
        node_id: String,
        decision: String,
        graph_revision: u64,
    },
    Paused {
        run_id: String,
        graph_revision: u64,
    },
    Resumed {
        run_id: String,
        graph_revision: u64,
    },
    Patched {
        run_id: String,
        graph_revision: u64,
    },
    Replayed {
        run_id: String,
        node_id: String,
        graph_revision: u64,
    },
    Cancelled {
        run_id: String,
        graph_revision: u64,
    },
    Finished {
        run_id: String,
        outcome: Outcome,
        graph_revision: u64,
    },
}

const WORKFLOW_EVENT_CHANNEL_CAPACITY: usize = 256;

type WorkflowEventSink = Rc<dyn Fn(&WorkflowEvent)>;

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
    pending: RefCell<Option<ExecutionRecord>>,
    lease: RefCell<Option<WorkLease>>,
    events: broadcast::Sender<WorkflowEvent>,
    event_sinks: RefCell<Vec<WorkflowEventSink>>,
}

mod execution;
mod recovery;

mod editing;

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
        let replay_id = store.replay_id(&run_id)?;
        let saved = store.load_run(&run_id)?;
        let input_identity = patch::digest(&json!({
            "workflow_id": definition.id(), "inputs": inputs, "allowed_scope": allowed_scope,
        }));
        let mut state = State::restore(definition, graph_revision, &input_identity, saved)?;
        state.replay_id = replay_id;
        state.paused = store.pause_id(&run_id)?.is_some();
        if let Some(failure) = store.load_failure(&run_id)? {
            if failure.input_identity != input_identity {
                return Err(state_error("failed workflow input identity changed"));
            }
            if state.destination == Destination::Node(failure.node_id.clone()) {
                state.failure = Some((failure.node_id, failure.message));
            }
        }
        if let Some(record) = store.load_execution(&run_id, &state.replay_id)? {
            recovery::project_execution(&mut state, &input_identity, &record)?;
        }
        Ok(Self(Rc::new(Runtime {
            run_id,
            inputs,
            input_identity,
            allowed_scope,
            store,
            host,
            cancel: CancellationToken::new(),
            state: RefCell::new(state),
            pending: RefCell::new(None),
            lease: RefCell::new(None),
            events: broadcast::channel(WORKFLOW_EVENT_CHANNEL_CAPACITY).0,
            event_sinks: RefCell::new(Vec::new()),
        })))
    }

    /// Subscribes to live [`WorkflowEvent`] notifications emitted on node and lifecycle transitions.
    pub fn subscribe(&self) -> broadcast::Receiver<WorkflowEvent> {
        self.0.events.subscribe()
    }

    pub(crate) fn on_event(&self, sink: WorkflowEventSink) {
        self.0.event_sinks.borrow_mut().push(sink);
    }

    fn emit(&self, event: WorkflowEvent) {
        let sinks = self.0.event_sinks.borrow().clone();
        for sink in sinks {
            sink(&event);
        }
        let _ = self.0.events.send(event);
    }

    /// Returns the stable run identifier used to key persisted checkpoints.
    pub fn id(&self) -> &str {
        &self.0.run_id
    }

    pub(crate) fn hold_lease(&self, lease: WorkLease) {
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
        if matches!(
            state.status(),
            WorkflowStatus::Ready | WorkflowStatus::Paused
        ) && let Destination::Node(id) = &state.destination
            && matches!(
                find_node(&state.definition.document.nodes, id)?.kind,
                NodeKind::HumanGate { .. }
            )
        {
            self.prepare_step(&mut state)?;
        }
        drop(state);
        Ok(self.status_and_pause()?.0)
    }

    pub(crate) fn snapshot(&self) -> Result<WorkflowSnapshot, WorkflowError> {
        // A live run owns its own advancement. Reading its snapshot must not enter
        // a new gate before the driver has emitted the corresponding event.
        let (status, pause_id) = self.status_and_pause()?;
        let state = self.0.state.borrow();
        Ok(WorkflowSnapshot {
            definition: state.definition.clone(),
            graph_revision: state.revision,
            completed: state.trail.clone(),
            reviews: self.reviews(),
            gate_target: match &status {
                WorkflowStatus::AwaitingHuman(_) => Some(self.gate_target(&state)?),
                _ => None,
            },
            pause_id,
            status,
        })
    }

    /// Only expose comparisons on the active path. Rewinding a node removes
    /// its old review together with the associated checkpoint.
    pub fn reviews(&self) -> Vec<super::FleetReview> {
        let state = self.0.state.borrow();
        state
            .trail
            .iter()
            .filter_map(|id| state.history.get(id))
            .flat_map(|artifact| artifact.reviews.iter().cloned())
            .collect()
    }

    /// Read only the commands on the active path. A rewind must never allow
    /// a discarded pass to authorize the replacement branch.
    pub(crate) fn command_checks(&self) -> Vec<super::CommandProof> {
        let state = self.0.state.borrow();
        state
            .trail
            .iter()
            .filter_map(|id| state.history.get(id))
            .flat_map(|artifact| artifact.checks.iter().cloned())
            .collect()
    }

    pub(crate) fn same_run(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    fn gate_target(&self, state: &State) -> Result<GateTarget, WorkflowError> {
        let gate = state
            .gate
            .as_ref()
            .ok_or_else(|| state_error("workflow is not waiting at a gate"))?;
        Ok(GateTarget {
            run_id: self.id().into(),
            node_id: gate.node_id.clone(),
            graph_revision: state.revision,
            replay_id: self.0.store.replay_id(self.id())?,
        })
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
        self.status_and_pause()
            .map(|(status, _)| status)
            .unwrap_or_else(|error| WorkflowStatus::Failed {
                node_id: self.id().to_owned(),
                message: error.to_string(),
            })
    }

    /// Read the durable pause and effective status from the same observation.
    pub fn status_and_pause(&self) -> Result<(WorkflowStatus, Option<String>), WorkflowError> {
        let pause_id = self.0.store.pause_id(self.id())?;
        let status = self.0.state.borrow().status();
        let status = match status {
            WorkflowStatus::Ready | WorkflowStatus::Paused => {
                if pause_id.is_some() {
                    WorkflowStatus::Paused
                } else {
                    WorkflowStatus::Ready
                }
            }
            status => status,
        };
        Ok((status, pause_id))
    }

    /// Loads the saved checkpoint for one node in this run.
    pub fn checkpoint(&self, node_id: &str) -> Result<Option<WorkflowCheckpoint>, WorkflowError> {
        Ok(self.0.store.load(&self.0.run_id, node_id)?)
    }

    /// Compatibility entry point. Prefer [`Self::try_pause_downstream`] to
    /// report storage errors and obtain the pause identity.
    pub fn pause_downstream(&self) {
        if let Err(error) = self.try_pause_downstream() {
            kiana_core::tracing::error!(%error, "workflow pause could not be saved; cancelling the run");
            self.0.state.borrow_mut().failure = Some((self.id().into(), error.to_string()));
            self.0.cancel.cancel();
        }
    }

    /// Persist a pause before returning its identity.
    pub fn try_pause_downstream(&self) -> Result<String, WorkflowError> {
        let pause_id = self.0.store.pause(self.id())?;
        let rev = {
            let mut state = self.0.state.borrow_mut();
            state.paused = true;
            state.revision
        };
        self.emit(WorkflowEvent::Paused {
            run_id: self.0.run_id.clone(),
            graph_revision: rev,
        });
        Ok(pause_id)
    }

    /// Compatibility entry point. It cannot release a durable user pause;
    /// callers must confirm the observed identity using [`Self::resume_downstream_at`].
    pub fn resume_downstream(&self) {
        if let Err(error) = self.resume_downstream_at(None) {
            kiana_core::tracing::warn!(%error, "workflow resume requires a current pause confirmation");
        }
    }

    /// Allows downstream execution only for the pause the user confirmed.
    pub fn resume_downstream_at(&self, expected: Option<&str>) -> Result<(), WorkflowError> {
        self.0.store.resume(self.id(), expected)?;
        let rev = {
            let mut state = self.0.state.borrow_mut();
            state.paused = false;
            state.revision
        };
        self.emit(WorkflowEvent::Resumed {
            run_id: self.0.run_id.clone(),
            graph_revision: rev,
        });
        Ok(())
    }

    /// Return the durable pause identity for a confirmation request.
    pub fn pause_id(&self) -> Result<Option<String>, WorkflowError> {
        Ok(self.0.store.pause_id(self.id())?)
    }

    /// Cancels this workflow run and any in-flight node execution.
    pub fn cancel(&self) {
        self.0.cancel.cancel();
        let rev = self.0.state.borrow().revision;
        self.emit(WorkflowEvent::Cancelled {
            run_id: self.0.run_id.clone(),
            graph_revision: rev,
        });
    }

    /// Returns a clone of this run's cancellation token for observing or propagating cancellation.
    pub fn cancellation_token(&self) -> CancellationToken {
        self.0.cancel.clone()
    }

    fn ensure_not_cancelled(&self) -> Result<(), WorkflowError> {
        if self.0.cancel.is_cancelled() {
            return Err(state_error(CANCELLED_MESSAGE));
        }
        Ok(())
    }

    fn replay(
        &self,
        state: &mut State,
        node_id: &str,
        expected_pause: Option<&str>,
    ) -> Result<(), WorkflowError> {
        if state.active.is_some() {
            return Err(state_error(
                "pause downstream and wait for the active node before replaying",
            ));
        }
        let position = state.trail.iter().position(|id| id == node_id);
        if position.is_none() && state.destination != Destination::Node(node_id.to_owned()) {
            return Err(state_error("replay target has not been reached"));
        }
        let journal = self.0.store.lock_execution(self.id())?;
        journal.check_replay(&state.replay_id)?;
        self.check_graph_revision(state.revision)?;
        let ids = descendants(&state.definition.document.nodes, node_id)?;
        let mut pending_result = self.0.pending.borrow().is_some();
        if let Some(record) = self.0.store.load_execution(self.id(), &state.replay_id)?
            && ids.contains(&record.node_id)
            && matches!(record.state, ExecutionState::Completed { .. })
        {
            pending_result |= self.checkpoint(&record.node_id)?.is_none();
        }
        if pending_result {
            return Err(state_error(
                "resume to save the original node result before replaying",
            ));
        }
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
                (checkpoint.graph_revision, &checkpoint.artifact),
            )?;
            passed.insert(id.clone(), artifact);
        }
        state.replay_id =
            journal.invalidate_for_pause(&ids, Some(&state.replay_id), expected_pause)?;
        state.trail.truncate(keep);
        state.history = passed;
        state.destination = Destination::Node(node_id.to_owned());
        state.failure = None;
        state.gate = None;
        state.feedback = None;
        Ok(())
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
        let passed = self.passed_step(state, definition, node_id, inputs, evaluation)?;
        let payload = serde_json::to_value(&passed.artifact)
            .map_err(|error| state_error(error.to_string()))?;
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
        Ok(passed)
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
mod tests;
