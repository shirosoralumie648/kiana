//! Decodes workflow start, patch, and run-control requests from IDE clients.

mod definitions;
mod projection;
mod requests;
use projection::{status_fields, terminal};
use requests::{ReplayRequest, ResumeRequest, RunAction, RunRequest};

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use hyper::{Method, StatusCode};
use kiana_session::fleet::AgentId;
use kiana_session::role_charter::RoleCharter;
use kiana_session::work_d0::types::WorkUid;
use kiana_session::work_engine::{WorkWorkflowTarget, WorkflowInspection};
use kiana_session::work_pm_v2::host_authority::WorkflowCheckpointStore;
use kiana_session::work_pm_v2::{WorkBudgetStatus, WorkProject, WorkStrategy};
use kiana_session::workflow::WorkflowDefinition;
use kiana_session::workflow::{
    FleetReview, GateDecision, GraphEdit, NodePatch, Outcome, WorkflowError, WorkflowRun,
    WorkflowStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

use crate::event_feed::EventChannel;

use super::SpaceFeed;

use super::work_governance::{WorkGovernance, WorkStart, WorkflowStart};
use super::{CheckpointAction, IdeError, State, WorkflowAction, engine_error, wire_error};
use crate::daemon::transport::ide::parse;

pub(super) struct Workflows {
    // Keyed by run ID. The same definition may run in different Works.
    runs: RefCell<BTreeMap<String, Rc<Run>>>,
    explicit_projects: RefCell<BTreeMap<String, String>>,
    store: WorkflowCheckpointStore,
    shutdown: CancellationToken,
    governance: WorkGovernance,
    start_lock: Mutex<()>,
}

struct Run {
    id: String,
    work_uid: Option<WorkUid>,
    project: Option<WorkProject>,
    engine: WorkflowRun,
    checkpoints: WorkflowCheckpointStore,
    driving: Cell<bool>,
    failure: RefCell<Option<String>>,
    published: RefCell<Option<Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchRequest {
    expected_run_id: Option<String>,
    expected_graph_revision: Option<u64>,
    edits: Vec<WireEdit>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum WireEdit {
    InsertAfter {
        after: String,
        node: Value,
    },
    Remove {
        node_id: String,
    },
    ReplaceGraph {
        entry: String,
        nodes: Vec<Value>,
    },
    Update {
        node_id: String,
        patch: WireNodePatch,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireNodePatch {
    model: Option<String>,
    thinking: Option<String>,
    prompt: Option<String>,
    write_scope: Option<Vec<String>>,
}

impl From<WireEdit> for GraphEdit {
    fn from(edit: WireEdit) -> Self {
        match edit {
            WireEdit::InsertAfter { after, node } => Self::InsertAfter { after, node },
            WireEdit::Remove { node_id } => Self::Remove { node_id },
            WireEdit::ReplaceGraph { entry, nodes } => Self::ReplaceGraph { entry, nodes },
            WireEdit::Update { node_id, patch } => Self::Update {
                node_id,
                patch: NodePatch {
                    model: patch.model,
                    thinking: patch.thinking,
                    prompt: patch.prompt,
                    write_scope: patch.write_scope,
                },
            },
        }
    }
}

impl Workflows {
    pub(super) fn new(store: WorkflowCheckpointStore, shutdown: CancellationToken) -> Self {
        Self {
            runs: RefCell::default(),
            explicit_projects: RefCell::default(),
            store,
            shutdown,
            governance: WorkGovernance::default(),
            start_lock: Mutex::new(()),
        }
    }

    pub(super) fn agent_charters(&self) -> Vec<(AgentId, RoleCharter)> {
        self.governance.agent_charters()
    }

    pub(super) fn project_for_agent(&self, agent: AgentId) -> Option<WorkProject> {
        self.governance.project_for_agent(agent)
    }

    /// Attaching after restart must recover the same run, Work and budget.
    /// Only an explicit mutating request may take the execution lease.
    fn attach(&self, state: &State, run_id: &str) -> Result<Rc<Run>, IdeError> {
        if let Some(run) = self.runs.borrow().get(run_id).cloned() {
            if run.engine.cancellation_token().is_cancelled() {
                return Err(IdeError::new(
                    StatusCode::CONFLICT,
                    "E_WORKFLOW_STATE",
                    "The workflow run was cancelled",
                ));
            }
            return Ok(run);
        }
        let work_uid = state
            .engine
            .workflow_work_uid(run_id)
            .map_err(engine_error)?;
        let engine = state
            .engine
            .attach_workflow(&state.fleet, run_id)
            .map_err(engine_error)?;
        let project = if let Some(uid) = &work_uid {
            let project = state
                .engine
                .restore_governed_project(&state.fleet, run_id)
                .map_err(engine_error)?;
            self.governance.remember(uid.clone(), project.clone());
            Some(project)
        } else {
            None
        };
        let run = Rc::new(Run::new(
            engine.id().to_owned(),
            engine,
            work_uid,
            project,
            self.store.clone(),
        ));
        self.runs.borrow_mut().insert(run.id.clone(), run.clone());
        Ok(run)
    }

    pub(super) async fn checkpoint_action(
        &self,
        state: &State,
        run_id: &str,
        action: CheckpointAction,
        body: &[u8],
    ) -> Result<Value, IdeError> {
        let actual = state
            .engine
            .workflow_work_uid(run_id)
            .map_err(engine_error)?;
        let focused = state.engine.active_work_uid().await.map_err(engine_error)?;
        if state.engine.on_pm_home() || (focused.is_some() && actual != focused) {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_WORKFLOW_SCOPE",
                "Select the Work that owns this workflow.",
            ));
        }
        match action {
            CheckpointAction::Status => {}
            CheckpointAction::Cancel => {
                state.engine.cancel_workflow(run_id).map_err(engine_error)?
            }
            CheckpointAction::Resume => {
                state.ensure_execution()?;
                let request: ResumeRequest = if body.is_empty() {
                    ResumeRequest::default()
                } else {
                    parse(body)?
                };
                let run = self.attach(state, run_id)?;
                state
                    .engine
                    .resume_workflow_checked_at(
                        &state.fleet,
                        &run.id,
                        request.expected_pause_id.as_deref(),
                    )
                    .await
                    .map_err(engine_error)?;
                run.failure.take();
                self.drive(run.engine.definition().id(), &run, state);
            }
        }
        let snapshot = state
            .engine
            .workflow_snapshot(run_id)
            .map_err(engine_error)?;
        let status = snapshot.status;
        let work_uid = state
            .engine
            .workflow_work_uid(run_id)
            .map_err(engine_error)?;
        let (status, node_id, message, outcome) = status_fields(status);
        Ok(
            json!({"run_id": run_id, "work_uid": work_uid, "status": status, "node_id": node_id, "message": message, "outcome": outcome, "pause_id": snapshot.pause_id}),
        )
    }

    pub(super) async fn dispatch(
        &self,
        state: &State,
        method: &Method,
        id: &str,
        action: WorkflowAction,
        body: &[u8],
    ) -> Result<Value, IdeError> {
        let run = match action {
            WorkflowAction::Definition => {
                let document = if *method == Method::PUT {
                    definitions::save(&state.root, id, definitions::decode(body)?)?
                } else {
                    definitions::open(&state.root, id)?
                };
                let (run, run_definition) = self.document_run(state, id).await?;
                return Ok(json!({
                    "id": id, "yaml": document.yaml, "definition": document.definition.as_value(),
                    "run": run, "run_definition": run_definition,
                }));
            }
            WorkflowAction::Run => {
                let request = if body.is_empty() {
                    RunRequest::default()
                } else {
                    parse(body)?
                };
                self.control(state, id, request).await?
            }
            WorkflowAction::PatchLive => {
                let patch: PatchRequest = parse(body)?;
                let run = self
                    .get(
                        state,
                        id,
                        &patch.expected_run_id,
                        patch.expected_graph_revision,
                    )
                    .await?;
                let edits = patch
                    .edits
                    .into_iter()
                    .map(GraphEdit::from)
                    .collect::<Vec<_>>();
                state
                    .engine
                    .workflow_patch_live(&run.id, &edits)
                    .await
                    .map_err(engine_error)?;
                run
            }
            WorkflowAction::ReplayNode => {
                state.ensure_execution()?;
                let replay: ReplayRequest = parse(body)?;
                if replay.continue_downstream == Some(false)
                    || (replay.expected_pause_id.is_some()
                        && replay.continue_downstream != Some(true))
                {
                    return Err(IdeError::invalid(
                        "Replay of a paused run requires confirmation that downstream execution will continue; single-step replay is not supported.",
                    ));
                }
                let run = self
                    .get(
                        state,
                        id,
                        &replay.expected_run_id,
                        replay.expected_graph_revision,
                    )
                    .await?;
                run.engine
                    .replay_node_at_pause_async(
                        &replay.node_id,
                        replay.expected_pause_id.as_deref(),
                    )
                    .await
                    .map_err(workflow_error)?;
                run.engine
                    .resume_downstream_at(replay.expected_pause_id.as_deref())
                    .map_err(workflow_error)?;
                run.failure.take();
                self.drive(id, &run, state);
                run
            }
        };
        let view = run.project(id, &state.feed)?;
        Ok(json!({"id": id, "run": view, "run_definition": run.engine.definition().as_value()}))
    }

    async fn get(
        &self,
        state: &State,
        id: &str,
        expected: &Option<String>,
        revision: Option<u64>,
    ) -> Result<Rc<Run>, IdeError> {
        let run_id = self.selected_id(state, id).await?.ok_or_else(|| {
            IdeError::not_found("The workflow has no active run in this conversation")
        })?;
        if expected.as_ref().is_some_and(|e| e != &run_id) {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_WORKFLOW_STATE",
                "The selected workflow run has changed.",
            ));
        }
        let run = self.attach(state, &run_id)?;
        if revision.is_some_and(|expected| expected != run.engine.graph_revision()) {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_WORKFLOW_STATE",
                "The workflow graph has changed.",
            ));
        }
        Ok(run)
    }

    async fn control(
        &self,
        state: &State,
        id: &str,
        request: RunRequest,
    ) -> Result<Rc<Run>, IdeError> {
        if !matches!(request.action, RunAction::Pause) {
            state.ensure_execution()?;
        }
        if matches!(request.action, RunAction::Start) {
            return self
                .start(
                    state,
                    id,
                    request.inputs.unwrap_or_else(|| json!({})),
                    request.work,
                    request.target,
                )
                .await;
        }
        if request.work.is_some() || request.target.is_some() {
            return Err(IdeError::invalid(
                "A Work context is only accepted when starting a workflow",
            ));
        }
        let run = self
            .get(
                state,
                id,
                &request.expected_run_id,
                request.expected_graph_revision,
            )
            .await?;
        match request.action {
            RunAction::Pause => {
                run.engine.try_pause_downstream().map_err(workflow_error)?;
            }
            RunAction::Resume => {
                state
                    .engine
                    .resume_workflow_checked_at(
                        &state.fleet,
                        &run.id,
                        request.expected_pause_id.as_deref(),
                    )
                    .await
                    .map_err(engine_error)?;
                run.failure.take();
                self.drive(id, &run, state);
            }
            RunAction::ApproveGate => {
                run.engine
                    .decide_gate_async(GateDecision::Approve {
                        output: request.output,
                    })
                    .await
                    .map_err(workflow_error)?;
                self.drive(id, &run, state);
            }
            RunAction::Start => unreachable!("starts are handled before loading the active run"),
        }
        Ok(run)
    }

    async fn start(
        &self,
        state: &State,
        id: &str,
        inputs: Value,
        work: Option<WorkStart>,
        target: Option<WorkWorkflowTarget>,
    ) -> Result<Rc<Run>, IdeError> {
        let _start = self.start_lock.lock().await;
        if target.is_some() && work.is_some() {
            return Err(IdeError::invalid("Select exactly one Work start method."));
        }
        let focused = state.engine.active_work_uid().await.map_err(engine_error)?;
        if focused.as_ref() != target.as_ref().map(|work| &work.work_uid) {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_WORKFLOW_SCOPE",
                "Workflow target does not match the focused Work.",
            ));
        }
        if state.engine.on_pm_home() {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_WORKFLOW_SCOPE",
                "Select a Work before starting a workflow.",
            ));
        }
        if let Some(previous_id) = self.selected_id(state, id).await? {
            let active = if let Some(existing) = self.runs.borrow().get(&previous_id) {
                !existing.engine.cancellation_token().is_cancelled()
                    && existing.failure.borrow().is_none()
                    && !terminal(&existing.engine.status())
            } else {
                !terminal(
                    &state
                        .engine
                        .workflow_status(&previous_id)
                        .map_err(engine_error)?,
                )
            };
            if active {
                return Err(IdeError::new(
                    StatusCode::CONFLICT,
                    "E_WORKFLOW_STATE",
                    "This workflow already has an active run. Resume the saved run.",
                ));
            }
        }
        let explicit = work.is_some();
        let document = definitions::open(&state.root, id)?;
        let run_id = uuid::Uuid::new_v4().to_string();
        let (engine, work_uid, project) = if let Some(target) = target {
            let uid = target.work_uid.clone();
            let (engine, project) = state
                .engine
                .start_focused_workflow(&state.fleet, document.definition, &run_id, inputs, target)
                .await
                .map_err(engine_error)?;
            self.governance.remember(uid.clone(), project.clone());
            (engine, Some(uid), Some(project))
        } else if let Some(work) = work {
            let (engine, uid, project) = self
                .governance
                .start(
                    &state.engine,
                    &state.session.session_id(),
                    &state.fleet,
                    &state.catalog,
                    work,
                    WorkflowStart {
                        definition: document.definition,
                        run_id: run_id.clone(),
                        inputs,
                        checkpoints: self.store.clone(),
                    },
                )
                .await?;
            (engine, Some(uid), Some(project))
        } else {
            let engine = state
                .engine
                .start_workflow(&state.fleet, document.definition, &run_id, inputs)
                .map_err(engine_error)?;
            (engine, None, None)
        };
        let run = Rc::new(Run::new(
            run_id,
            engine,
            work_uid,
            project,
            self.store.clone(),
        ));
        if explicit {
            self.explicit_projects
                .borrow_mut()
                .insert(id.to_owned(), run.id.clone());
        } else {
            self.explicit_projects.borrow_mut().remove(id);
        }
        self.runs
            .borrow_mut()
            .insert(run.id.clone(), Rc::clone(&run));
        self.drive(id, &run, state);
        Ok(run)
    }

    fn drive(&self, id: &str, run: &Rc<Run>, state: &State) {
        if run.driving.replace(true) {
            return;
        }
        let id = id.to_owned();
        let run = Rc::clone(run);
        let feed = state.feed.clone();
        let engine = state.engine.clone();
        let session = state.session.clone();
        let shutdown = self.shutdown.clone();
        tokio::task::spawn_local(async move {
            let mut wf_events = run.engine.subscribe();
            let mut wf_events_closed = false;
            let execution = engine.advance_workflow(&run.engine);
            tokio::pin!(execution);
            // Slow fallback tick for governed budget updates; node & gate changes arrive
            // immediately through `WorkflowEvent` push notifications.
            let mut updates = tokio::time::interval(Duration::from_millis(500));
            updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    result = &mut execution => {
                        if let Err(error) = result {
                            run.failure.replace(Some(error.to_string()));
                        }
                        break;
                    }
                    event = wf_events.recv(), if !wf_events_closed => {
                        match event {
                            Ok(_) | Err(RecvError::Lagged(_)) => { if run.project(&id, &feed).is_err() { kiana_core::tracing::warn!("workflow projection unavailable"); } }
                            Err(RecvError::Closed) => wf_events_closed = true,
                        }
                    }
                    _ = updates.tick() => { if run.project(&id, &feed).is_err() { kiana_core::tracing::warn!("workflow projection unavailable"); } }
                }
            }
            run.driving.set(false);
            if run.work_uid.is_some() && terminal(&run.engine.status()) {
                // The Work CAS is complete. Reload the actual owner and its
                // revision before allowing a submit from the Evidence panel.
                feed.publish(
                    EventChannel::Durable,
                    crate::daemon::work_http::WORK_UPDATED,
                    json!({
                        "session_id": session.session_id(),
                        "active_work_id": session.active_work().map(|id| id.0),
                        "pm_home": session.on_pm_home(),
                    }),
                );
            }
            if run.project(&id, &feed).is_err() {
                kiana_core::tracing::warn!("workflow projection unavailable");
            }
        });
    }
}

pub(super) fn workflow_error(error: WorkflowError) -> IdeError {
    let (status, code) = match error {
        WorkflowError::Boundary(_) => (StatusCode::FORBIDDEN, "E_FLEET_PERMISSION"),
        WorkflowError::State(_) => (StatusCode::CONFLICT, "E_WORKFLOW_STATE"),
        WorkflowError::Definition(_) | WorkflowError::Expression(_) => {
            (StatusCode::BAD_REQUEST, "E_INVALID_WORKFLOW")
        }
        WorkflowError::Execution { .. } => (StatusCode::UNPROCESSABLE_ENTITY, "E_WORKFLOW_NODE"),
        WorkflowError::Io(error) => return error.into(),
        WorkflowError::Checkpoint(
            kiana_core::storage::workflow_checkpoint::WorkflowCheckpointError::PauseChanged(_),
        ) => (StatusCode::CONFLICT, "E_WORKFLOW_STATE"),
        WorkflowError::Checkpoint(_) => return IdeError::internal(),
    };
    wire_error(status, code, error)
}
