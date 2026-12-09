//! Routes local IDE requests to Fleet, workflow, and Work services.

mod catalog;
mod control;
mod work_governance;
mod workflows;

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::FuturesUnordered;
use hyper::{Method, Request, Response, StatusCode, body::Incoming};
use kiana_session::agent_session::AgentSession;
use kiana_session::fleet::{Fleet, FleetError};
use kiana_session::work_engine::{WorkEngine, WorkEngineError};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::daemon::{ServerBody, body::read_rpc_body, json_response, percent_decode};
use crate::event_feed::EventFeed;

use super::IdeError;

const MAX_IN_FLIGHT: usize = 32;

#[derive(Clone)]
pub(in crate::daemon) struct FleetApi(mpsc::Sender<Pending>);

struct Pending {
    method: Method,
    route: Route,
    body: Vec<u8>,
    cancel: CancellationToken,
    reply: oneshot::Sender<Result<Value, IdeError>>,
}

struct State {
    root: PathBuf,
    session: AgentSession,
    engine: WorkEngine,
    fleet: Fleet,
    catalog: catalog::Catalog,
    control: control::Control,
    workflows: workflows::Workflows,
    feed: EventFeed,
}

impl FleetApi {
    pub(in crate::daemon) fn new(
        root: &Path,
        session: AgentSession,
        feed: EventFeed,
        shutdown: CancellationToken,
    ) -> io::Result<Self> {
        let root = root.canonicalize()?;
        let engine = session.work_engine();
        let fleet = engine.fleet().map_err(io::Error::other)?;
        let state = State {
            catalog: catalog::Catalog::new(&root, &session, engine.clone()),
            control: control::Control::new(&fleet),
            workflows: workflows::Workflows::new(engine.workflow_checkpoints()?, shutdown.clone()),
            root,
            session,
            engine,
            fleet,
            feed,
        };
        let (sender, receiver) = mpsc::channel(MAX_IN_FLIGHT);
        tokio::task::spawn_local(service(state, shutdown, receiver));
        Ok(Self(sender))
    }

    pub(in crate::daemon) async fn route(
        &self,
        request: Request<Incoming>,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Response<ServerBody> {
        let result = self.request(request, cancel, timeout).await;
        match result {
            Ok(result) => json_response(&result),
            Err(response) => *response,
        }
    }

    async fn request(
        &self,
        request: Request<Incoming>,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Result<Value, Box<Response<ServerBody>>> {
        let route = Route::parse(request.uri().path())
            .ok_or_else(|| Box::new(unknown_endpoint().into_response()))?;
        let method = request.method().clone();
        if !route.methods().contains(&method.as_str()) {
            return Err(Box::new(
                IdeError::new(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "E_METHOD_NOT_ALLOWED",
                    "Unsupported method for this endpoint",
                )
                .into_response(),
            ));
        }
        let body = if matches!(method, Method::POST | Method::PUT) {
            read_rpc_body(request.into_body(), cancel, timeout).await?
        } else {
            Vec::new()
        };
        let (reply, response) = oneshot::channel();
        let pending = Pending {
            method,
            route,
            body,
            cancel: cancel.clone(),
            reply,
        };
        self.0.try_send(pending).map_err(|_| {
            Box::new(
                IdeError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "E_FLEET_BUSY",
                    "The local fleet service cannot accept this request",
                )
                .into_response(),
            )
        })?;
        let response = response.await.unwrap_or_else(|_| Err(IdeError::internal()));
        response.map_err(|error| Box::new(error.into_response()))
    }
}

async fn service(state: State, shutdown: CancellationToken, mut receiver: mpsc::Receiver<Pending>) {
    let mut active = FuturesUnordered::new();
    let mut updates = tokio::time::interval(Duration::from_millis(200));
    updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            _ = updates.tick() => state.project_fleet(),
            Some(_) = active.next(), if !active.is_empty() => {},
            request = receiver.recv(), if active.len() < MAX_IN_FLIGHT => {
                let Some(request) = request else { break };
                active.push(state.dispatch(request));
            }
        }
    }
}

impl State {
    fn project_fleet(&self) {
        for (agent, charter) in self.workflows.agent_charters() {
            self.control
                .observe_work_charter(&self.catalog, agent, charter, &self.feed);
        }
        self.control.project(&self.fleet, &self.feed);
    }

    async fn dispatch(&self, pending: Pending) {
        if pending.cancel.is_cancelled() {
            return;
        }
        let result = match pending.route {
            Route::Agents => Ok(self.catalog.agents()),
            Route::Agent(id) => self.catalog.role(&pending.method, &id, &pending.body),
            Route::Tree => Ok(self.control.tree(&self.fleet)),
            Route::Fleet(action) => self.fleet_action(action, &pending.body).await,
            Route::Tasks => self
                .control
                .tasks(&self.fleet, &pending.method, &pending.body),
            Route::Charters => self.catalog.charters(),
            Route::Charter(id) => {
                self.catalog
                    .charter(&pending.method, &id, &pending.body, &self.feed)
            }
            Route::Workflows => self
                .engine
                .workflow_ids()
                .map(|ids| json!({"ids": ids}))
                .map_err(engine_error),
            Route::Workflow(id, action) => {
                self.workflows
                    .dispatch(self, &pending.method, &id, action, &pending.body)
                    .await
            }
            Route::WorkflowRuns => self
                .engine
                .workflow_runs()
                .map(|ids| json!({"ids": ids}))
                .map_err(engine_error),
            Route::WorkflowRun(id, operation) => {
                self.workflows.checkpoint_action(self, &id, operation)
            }
        };
        let _ = pending.reply.send(result);
    }

    async fn fleet_action(&self, action: FleetAction, body: &[u8]) -> Result<Value, IdeError> {
        if matches!(
            action,
            FleetAction::Spawn | FleetAction::Send | FleetAction::Handoff | FleetAction::Resume,
        ) {
            self.ensure_execution()?;
        }
        self.control.mutate(self, action, body).await
    }

    fn ensure_execution(&self) -> Result<(), IdeError> {
        match self.session.execution_refusal() {
            Some(reason) => Err(wire_error(
                StatusCode::FORBIDDEN,
                "E_FLEET_PERMISSION",
                reason,
            )),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Copy)]
enum FleetAction {
    Spawn,
    Send,
    Patch,
    Handoff,
    Pause,
    Resume,
    Cancel,
}

#[derive(Clone, Copy)]
enum WorkflowAction {
    Definition,
    Run,
    PatchLive,
    ReplayNode,
}

#[derive(Clone, Copy)]
enum CheckpointAction {
    Status,
    Resume,
    Cancel,
}

enum Route {
    Agents,
    Agent(String),
    Tree,
    Fleet(FleetAction),
    Tasks,
    Charters,
    Charter(String),
    Workflows,
    Workflow(String, WorkflowAction),
    WorkflowRuns,
    WorkflowRun(String, CheckpointAction),
}

impl Route {
    fn parse(path: &str) -> Option<Self> {
        let prefix = path.strip_prefix("/api/v1/")?;
        let mut parts = prefix.split('/');
        let collection = parts.next()?;
        let item = parts.next();
        let operation = parts.next();
        if parts.next().is_some() {
            return None;
        }
        match (collection, item, operation) {
            ("agents", None, None) => Some(Self::Agents),
            ("agents", Some(id), None) if valid_id(id) => Some(Self::Agent(id.into())),
            ("fleet", Some("tree"), None) => Some(Self::Tree),
            ("fleet", Some(action), None) => Some(Self::Fleet(match action {
                "spawn" => FleetAction::Spawn,
                "send" => FleetAction::Send,
                "patch" => FleetAction::Patch,
                "handoff" => FleetAction::Handoff,
                "pause" => FleetAction::Pause,
                "resume" => FleetAction::Resume,
                "cancel" => FleetAction::Cancel,
                _ => return None,
            })),
            ("tasks", None, None) => Some(Self::Tasks),
            ("charters", None, None) => Some(Self::Charters),
            ("charters", Some(id), None) => {
                let id = percent_decode(id);
                valid_charter_id(&id).then_some(Self::Charter(id))
            }
            ("workflows", None, None) => Some(Self::Workflows),
            ("workflows", Some(id), action) if valid_workflow_id(id) => Some(Self::Workflow(
                id.into(),
                match action {
                    None => WorkflowAction::Definition,
                    Some("run") => WorkflowAction::Run,
                    Some("patch_live") => WorkflowAction::PatchLive,
                    Some("replay_node") => WorkflowAction::ReplayNode,
                    _ => return None,
                },
            )),
            ("workflow-runs", None, None) => Some(Self::WorkflowRuns),
            ("workflow-runs", Some(id), action) if valid_workflow_id(id) => {
                Some(Self::WorkflowRun(
                    id.into(),
                    match action {
                        None => CheckpointAction::Status,
                        Some("resume") => CheckpointAction::Resume,
                        Some("cancel") => CheckpointAction::Cancel,
                        _ => return None,
                    },
                ))
            }
            _ => None,
        }
    }

    fn methods(&self) -> &'static [&'static str] {
        match self {
            Self::Agent(_) => &["GET", "PUT", "DELETE"],
            Self::Charter(_) | Self::Workflow(_, WorkflowAction::Definition) => &["GET", "PUT"],
            Self::Tasks => &["GET", "POST"],
            Self::Agents
            | Self::Tree
            | Self::Charters
            | Self::Workflows
            | Self::WorkflowRuns
            | Self::WorkflowRun(_, CheckpointAction::Status) => &["GET"],
            Self::Fleet(_) | Self::Workflow(_, _) | Self::WorkflowRun(_, _) => &["POST"],
        }
    }
}

pub(in crate::daemon) fn is_path(path: &str) -> bool {
    path.strip_prefix("/api/v1/").is_some_and(|path| {
        matches!(
            path.split('/').next(),
            Some("agents" | "fleet" | "tasks" | "charters" | "workflows" | "workflow-runs")
        )
    })
}

pub(in crate::daemon) fn allowed_methods(path: &str) -> &'static [&'static str] {
    Route::parse(path).map_or(&[], |route| route.methods())
}

fn valid_id(id: &str) -> bool {
    valid_workflow_id(id) && id.starts_with(|c: char| c.is_ascii_alphanumeric())
}

fn valid_charter_id(id: &str) -> bool {
    id.len() <= 400
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
}

fn valid_workflow_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn unknown_endpoint() -> IdeError {
    IdeError::not_found("Unknown local fleet endpoint")
}

fn wire_error(status: StatusCode, code: &'static str, error: impl std::fmt::Display) -> IdeError {
    IdeError {
        status,
        body: json!({"code": code, "message": error.to_string()}),
    }
}

fn fleet_error(error: FleetError) -> IdeError {
    let (status, code) = match error {
        FleetError::UnknownAgent(_) | FleetError::UnknownRole(_) => {
            (StatusCode::NOT_FOUND, "E_NOT_FOUND")
        }
        FleetError::Permission(_) => (StatusCode::FORBIDDEN, "E_FLEET_PERMISSION"),
        FleetError::MailboxFull => (StatusCode::CONFLICT, "E_FLEET_MAILBOX_FULL"),
        FleetError::Invalid(_) | FleetError::HopLimit | FleetError::Isolation(_) => {
            (StatusCode::BAD_REQUEST, "E_INVALID_PARAMS")
        }
        FleetError::Durability(_) | FleetError::Executor(_) | FleetError::Io(_) => {
            return IdeError::internal();
        }
    };
    wire_error(status, code, error)
}

fn engine_error(error: WorkEngineError) -> IdeError {
    match error {
        WorkEngineError::Fleet(error) => fleet_error(error),
        WorkEngineError::Workflow(error) => workflows::workflow_error(error),
        WorkEngineError::Project(error) => work_governance::work_error(error),
        WorkEngineError::Io(error) => error.into(),
        WorkEngineError::Store(_) | WorkEngineError::Commit(_) => IdeError::internal(),
        WorkEngineError::NotFound(_) | WorkEngineError::WorkNotFound(_) => {
            wire_error(StatusCode::NOT_FOUND, "E_NOT_FOUND", error)
        }
        WorkEngineError::Invalid(_) => {
            wire_error(StatusCode::BAD_REQUEST, "E_INVALID_PARAMS", error)
        }
        WorkEngineError::Refused(_) => {
            wire_error(StatusCode::FORBIDDEN, "E_FLEET_PERMISSION", error)
        }
        WorkEngineError::LedgerDisabled | WorkEngineError::State(_) => {
            wire_error(StatusCode::CONFLICT, "E_WORK_UNAVAILABLE", error)
        }
    }
}
