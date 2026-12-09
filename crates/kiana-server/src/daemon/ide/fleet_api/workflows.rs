//! Decodes workflow start, patch, and run-control requests from IDE clients.

mod definitions;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use hyper::{Method, StatusCode};
use kiana_session::fleet::AgentId;
use kiana_session::role_charter::RoleCharter;
use kiana_session::work_d0::types::WorkUid;
use kiana_session::work_pm_v2::WorkProject;
use kiana_session::work_pm_v2::host_authority::WorkflowCheckpointStore;
use kiana_session::workflow::{
    GateDecision, GraphEdit, NodePatch, Outcome, WorkflowError, WorkflowRun, WorkflowStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::event_feed::EventChannel;

use super::SpaceFeed;

use super::work_governance::{WorkGovernance, WorkStart, WorkflowStart};
use super::{CheckpointAction, IdeError, State, WorkflowAction, engine_error, wire_error};
use crate::daemon::transport::ide::parse;

pub(super) struct Workflows {
    runs: RefCell<BTreeMap<String, Rc<Run>>>,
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
    pause_requested: Cell<bool>,
    failure: RefCell<Option<String>>,
    published: RefCell<Option<Value>>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRequest {
    #[serde(default)]
    action: RunAction,
    inputs: Option<Value>,
    output: Option<Value>,
    work: Option<WorkStart>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RunAction {
    #[default]
    Start,
    Pause,
    Resume,
    ApproveGate,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchRequest {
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayRequest {
    node_id: String,
}

impl Workflows {
    pub(super) fn new(store: WorkflowCheckpointStore, shutdown: CancellationToken) -> Self {
        Self {
            runs: RefCell::default(),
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

    pub(super) fn checkpoint_action(
        &self,
        state: &State,
        run_id: &str,
        action: CheckpointAction,
    ) -> Result<Value, IdeError> {
        match action {
            CheckpointAction::Status => {}
            CheckpointAction::Cancel => {
                state.engine.cancel_workflow(run_id).map_err(engine_error)?
            }
            CheckpointAction::Resume => {
                state.ensure_execution()?;
                let engine = state
                    .engine
                    .resume_workflow(&state.fleet, run_id)
                    .map_err(engine_error)?;
                let live = self
                    .runs
                    .borrow()
                    .values()
                    .find(|run| run.id == engine.id())
                    .cloned();
                let run = live.unwrap_or_else(|| {
                    Rc::new(Run::new(
                        engine.id().to_owned(),
                        engine,
                        None,
                        None,
                        self.store.clone(),
                    ))
                });
                run.pause_requested.set(false);
                run.failure.take();
                self.drive(run.engine.definition().id(), &run, state);
            }
        }
        let status = state.engine.workflow_status(run_id).map_err(engine_error)?;
        let work_uid = state
            .engine
            .workflow_work_uid(run_id)
            .map_err(engine_error)?;
        let (status, node_id, message, outcome) = status_fields(status);
        Ok(
            json!({"run_id": run_id, "work_uid": work_uid, "status": status, "node_id": node_id, "message": message, "outcome": outcome}),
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
                let run = self.runs.borrow().get(id).map(|run| run.view());
                let run_definition = self
                    .runs
                    .borrow()
                    .get(id)
                    .map(|run| run.engine.definition().as_value().clone());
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
                let run = self.get(id)?;
                let patch: PatchRequest = parse(body)?;
                let edits = patch
                    .edits
                    .into_iter()
                    .map(GraphEdit::from)
                    .collect::<Vec<_>>();
                run.engine
                    .patch_live_async(&edits)
                    .await
                    .map_err(workflow_error)?;
                run
            }
            WorkflowAction::ReplayNode => {
                state.ensure_execution()?;
                let run = self.get(id)?;
                let replay: ReplayRequest = parse(body)?;
                run.engine
                    .replay_node_async(&replay.node_id)
                    .await
                    .map_err(workflow_error)?;
                run.engine.resume_downstream();
                run.pause_requested.set(false);
                run.failure.take();
                self.drive(id, &run, state);
                run
            }
        };
        let view = run.project(id, &state.feed);
        Ok(json!({"id": id, "run": view, "run_definition": run.engine.definition().as_value()}))
    }

    fn get(&self, id: &str) -> Result<Rc<Run>, IdeError> {
        let run = self
            .runs
            .borrow()
            .get(id)
            .cloned()
            .ok_or_else(|| IdeError::not_found("The workflow has no active run"))?;
        if run.engine.cancellation_token().is_cancelled() {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_WORKFLOW_STATE",
                "The workflow run was cancelled",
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
                )
                .await;
        }
        if request.work.is_some() {
            return Err(IdeError::invalid(
                "A Work context is only accepted when starting a workflow",
            ));
        }
        let run = self.get(id)?;
        match request.action {
            RunAction::Pause => {
                run.engine.pause_downstream();
                run.pause_requested.set(true);
            }
            RunAction::Resume => {
                state
                    .engine
                    .resume_workflow(&state.fleet, &run.id)
                    .map_err(engine_error)?;
                run.pause_requested.set(false);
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
    ) -> Result<Rc<Run>, IdeError> {
        let _start = self.start_lock.lock().await;
        if let Some(existing) = self.runs.borrow().get(id)
            && !existing.engine.cancellation_token().is_cancelled()
            && !matches!(
                existing.engine.status(),
                WorkflowStatus::Finished { .. } | WorkflowStatus::Failed { .. }
            )
            && existing.failure.borrow().is_none()
        {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_WORKFLOW_STATE",
                "This workflow already has an active run",
            ));
        }
        let document = definitions::open(&state.root, id)?;
        let run_id = uuid::Uuid::new_v4().to_string();
        let (engine, work_uid, project) = if let Some(work) = work {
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
        self.runs
            .borrow_mut()
            .insert(id.to_owned(), Rc::clone(&run));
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
        let shutdown = self.shutdown.clone();
        tokio::task::spawn_local(async move {
            let execution = engine.advance_workflow(&run.engine);
            tokio::pin!(execution);
            let mut updates = tokio::time::interval(Duration::from_millis(100));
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
                    _ = updates.tick() => { run.project(&id, &feed); }
                }
            }
            run.driving.set(false);
            run.project(&id, &feed);
        });
    }
}

impl Run {
    fn new(
        id: String,
        engine: WorkflowRun,
        work_uid: Option<WorkUid>,
        project: Option<WorkProject>,
        checkpoints: WorkflowCheckpointStore,
    ) -> Self {
        Self {
            id,
            work_uid,
            project,
            engine,
            checkpoints,
            driving: Cell::new(false),
            pause_requested: Cell::new(false),
            failure: RefCell::default(),
            published: RefCell::default(),
        }
    }

    fn view(&self) -> Value {
        let (status, node_id, message, outcome) = status_fields(self.engine.status());
        let failure = self.failure.borrow();
        let (status, message) = match &*failure {
            _ if self.engine.cancellation_token().is_cancelled() => {
                ("failed", Some("workflow run cancelled"))
            }
            Some(error) => ("failed", Some(error.as_str())),
            None => (status, message.as_deref()),
        };
        let definition = self.engine.definition();
        let checkpoints = self.checkpoints.load_run(&self.id).unwrap_or_default();
        let failed_checkpoint = if outcome == Some(Outcome::Failed) {
            // A terminal failure still saves its checkpoint so the node can
            // be replayed. The previous links distinguish it from upstream nodes.
            let predecessors: BTreeSet<_> = checkpoints
                .values()
                .filter_map(|checkpoint| checkpoint.artifact["previous"].as_str())
                .collect();
            let mut leaves = checkpoints
                .keys()
                .map(String::as_str)
                .filter(|id| !predecessors.contains(id));
            leaves.next().filter(|_| leaves.next().is_none())
        } else {
            None
        };
        let nodes = definition.as_value()["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|node| node["id"].as_str())
            .map(|id| {
                let state = if node_id.as_deref() == Some(id) {
                    status
                } else if failed_checkpoint == Some(id) {
                    "failed"
                } else if checkpoints.contains_key(id) {
                    "passed"
                } else {
                    "pending"
                };
                json!({"id": id, "status": state})
            })
            .collect::<Vec<_>>();
        let budget = self
            .project
            .as_ref()
            .and_then(|project| project.budget().ok())
            .map(|budget| {
                json!({
                    "limit_usd": budget.limit_usd, "spent_usd": budget.spent_usd,
                    "reserved_usd": budget.reserved_usd, "warning": budget.warning,
                })
            });
        json!({
            "run_id": self.id, "work_uid": self.work_uid,
            "graph_revision": self.engine.graph_revision(), "status": status,
            "node_id": node_id, "message": message, "outcome": outcome, "nodes": nodes,
            "pause_requested": self.pause_requested.get(), "budget": budget,
        })
    }

    fn project(&self, workflow: &str, feed: &SpaceFeed) -> Value {
        let view = self.view();
        let mut published = self.published.borrow_mut();
        if published.as_ref() != Some(&view) {
            feed.publish(
                EventChannel::Durable,
                "workflow.node_updated",
                json!({
                    "workflow_id": workflow, "node_id": view["node_id"], "run": view,
                }),
            );
            *published = Some(view.clone());
        }
        view
    }
}

fn status_fields(
    status: WorkflowStatus,
) -> (
    &'static str,
    Option<String>,
    Option<String>,
    Option<Outcome>,
) {
    match status {
        WorkflowStatus::Ready => ("ready", None, None, None),
        WorkflowStatus::Running { node_id } => ("running", Some(node_id), None, None),
        WorkflowStatus::Paused => ("paused", None, None, None),
        WorkflowStatus::AwaitingHuman(gate) => (
            "awaiting_human",
            Some(gate.node_id),
            Some(gate.prompt),
            None,
        ),
        WorkflowStatus::Failed { node_id, message } => {
            ("failed", Some(node_id), Some(message), None)
        }
        WorkflowStatus::Finished { outcome, .. } => ("finished", None, None, Some(outcome)),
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
        WorkflowError::Checkpoint(_) => return IdeError::internal(),
    };
    wire_error(status, code, error)
}
