//! Fleet runs local agents with scoped authority, isolated workspaces, and a shared task board.

mod activity;
mod authority;
pub(crate) mod batch_read;
mod context;
mod control;
mod delivery;
mod durability;
mod lifecycle;
mod localization;
pub mod registry;
pub use localization::{Localization, LocationCandidate, LocationState};
pub(crate) mod scope;
mod session_executor;
pub mod tasks;
mod types;
mod workspace;

pub(crate) use activity::within_node;
pub use activity::{
    ProviderActivity, RequestActivity, RequestState, WorkerActivity, WorkflowActivity,
};
pub use context::{FleetContext, FleetExecutor, FleetProgress};
pub use session_executor::*;
pub use tasks::{FleetTask, TaskBoard, TaskSpec};
pub use types::*;

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::FutureExt;
use tokio::sync::{Notify, broadcast};
use tokio_util::sync::CancellationToken;

use crate::subagent::{IsolatedWorkspace, IsolationMode, IsolationOptions, create_workspace};

use self::authority::{PreparedRole, agent_authority, prepare_role};
use self::lifecycle::{cleanup, finalize};
use self::registry::{RoleDefinition, RoleRegistry};
use self::scope::overlaps;

const MAX_AGENT_DEPTH: usize = 8;
const MAX_FAN_OUT: usize = 32;
const CANCEL_DRAIN: Duration = Duration::from_secs(5);
const FLEET_EVENT_CHANNEL_CAPACITY: usize = 256;

type FleetEventSink = Rc<dyn Fn(&FleetEvent)>;
/// Shared handle for managing a Fleet on its owning Tokio `LocalSet`.
#[derive(Clone)]
pub struct Fleet(Rc<FleetInner>);

pub(crate) struct WeakFleet(std::rc::Weak<FleetInner>);

impl WeakFleet {
    pub(crate) fn upgrade(&self) -> Option<Fleet> {
        self.0.upgrade().map(Fleet)
    }
}

struct FleetInner {
    workspace: PathBuf,
    isolation_options: IsolationOptions,
    registry: RefCell<RoleRegistry>,
    authority: FleetAuthority,
    executor: Rc<dyn FleetExecutor>,
    entries: RefCell<BTreeMap<AgentId, AgentEntry>>,
    audit: RefCell<Vec<FleetAuditEvent>>,
    deliveries: RefCell<delivery::DeliveryLog>,
    tasks: TaskBoard,
    durability: RefCell<Option<durability::Durability>>,
    events: broadcast::Sender<FleetEvent>,
    event_sinks: RefCell<Vec<FleetEventSink>>,
}

impl Drop for FleetInner {
    fn drop(&mut self) {
        for entry in self.entries.get_mut().values() {
            let mut state = entry.state.borrow_mut();
            if state.status == AgentStatus::Running {
                state.stop = Some(StopRequest::Cancel(CancelPolicy::Retain));
                state.cancel.cancel();
            }
        }
    }
}

#[derive(Clone)]
struct AgentEntry {
    state: Rc<RefCell<AgentState>>,
    changed: Rc<Notify>,
}

struct AgentState {
    id: AgentId,
    request: SpawnRequest,
    role: RoleDefinition,
    prepared: PreparedRole,
    status: AgentStatus,
    workspace: Option<IsolatedWorkspace>,
    cwd: PathBuf,
    started: Option<Instant>,
    elapsed: Duration,
    cancel: CancellationToken,
    stop: Option<StopRequest>,
    generation: u64,
    restored: bool,
    binding: Option<activity::Binding>,
    on_terminal: Option<Box<dyn FnOnce()>>,
    revision: u64,
    mailbox: VecDeque<FleetMessage>,
    message_hop: u8,
    pending_patch: Option<control::PendingPatch>,
    needs_approval: bool,
    current_tool: Option<String>,
    effective_thinking: String,
    cost: f64,
    tokens: u64,
    read: FleetRead,
    handoff: Option<HandoffSnapshot>,
    cleanup_error: Option<String>,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum StopRequest {
    Pause,
    Cancel(CancelPolicy),
    Budget,
}

impl Fleet {
    pub(crate) fn downgrade(&self) -> WeakFleet {
        WeakFleet(Rc::downgrade(&self.0))
    }

    pub fn new(
        registry: RoleRegistry,
        workspace: impl Into<PathBuf>,
        authority: FleetAuthority,
        executor: Rc<dyn FleetExecutor>,
    ) -> Self {
        Self::with_options(
            registry,
            workspace,
            authority,
            executor,
            IsolationOptions::default(),
        )
    }

    pub fn with_options(
        registry: RoleRegistry,
        workspace: impl Into<PathBuf>,
        authority: FleetAuthority,
        executor: Rc<dyn FleetExecutor>,
        isolation_options: IsolationOptions,
    ) -> Self {
        let fleet = Self(Rc::new(FleetInner {
            workspace: workspace.into(),
            isolation_options,
            registry: RefCell::new(registry),
            authority,
            executor,
            entries: RefCell::new(BTreeMap::new()),
            audit: RefCell::new(Vec::new()),
            deliveries: RefCell::new(delivery::DeliveryLog::default()),
            tasks: TaskBoard::default(),
            durability: RefCell::new(None),
            events: broadcast::channel(FLEET_EVENT_CHANNEL_CAPACITY).0,
            event_sinks: RefCell::new(Vec::new()),
        }));
        fleet.0.tasks.bind(Rc::downgrade(&fleet.0));
        fleet
    }

    /// Subscribes to live [`FleetEvent`] transitions pushed immediately on state changes.
    pub fn subscribe(&self) -> broadcast::Receiver<FleetEvent> {
        self.0.events.subscribe()
    }

    pub(crate) fn on_event(&self, sink: FleetEventSink) {
        self.0.event_sinks.borrow_mut().push(sink);
    }

    pub(super) fn emit(&self, event: FleetEvent) {
        self.notify_terminal(&event);
        let sinks = self.0.event_sinks.borrow().clone();
        for sink in sinks {
            sink(&event);
        }
        let _ = self.0.events.send(event);
    }

    pub fn tasks(&self) -> TaskBoard {
        self.0.tasks.clone()
    }
    /// Claims a task for an active agent whose write scope covers it.
    pub fn claim_task(&self, task: &str, agent: AgentId) -> Result<(), FleetError> {
        let entry = self.entry(agent)?;
        let state = entry.state.borrow();
        if !matches!(state.status, AgentStatus::Running | AgentStatus::Paused) {
            return Err(bad_status("claim a task", state.status));
        }
        let previous =
            self.0
                .tasks
                .claim_scoped(task, agent, &state.prepared.config.write_scope)?;
        drop(state);
        if let Err(error) = self.flush_checkpoint() {
            self.0.tasks.restore_claim(task, previous);
            return Err(error);
        }
        self.emit(FleetEvent::TaskUpdated {
            task_id: task.to_owned(),
            action: "claim".to_owned(),
            owner: Some(agent),
            completed: false,
        });
        Ok(())
    }

    pub fn set_workspace_trusted(&self, trusted: bool) {
        self.0.registry.borrow_mut().set_workspace_trusted(trusted);
    }
    /// Admits one agent using the same scope and authority checks as batch dispatch.
    pub async fn spawn(&self, request: SpawnRequest) -> Result<AgentId, FleetError> {
        Ok(self.spawn_many(vec![request]).await?.remove(0))
    }

    /// Prepare the whole fan-out before dispatching any agent. A failed admission
    /// removes previously prepared worktrees and starts no agent from the batch.
    pub async fn spawn_many(
        &self,
        requests: Vec<SpawnRequest>,
    ) -> Result<Vec<AgentId>, FleetError> {
        if requests.is_empty() || requests.len() > MAX_FAN_OUT {
            return Err(FleetError::Invalid(format!(
                "fan-out must contain 1..={MAX_FAN_OUT} agents"
            )));
        }
        let admissions = self.plan_fan_out(requests)?;
        let mut entries = Vec::with_capacity(admissions.len());
        for (request, role, prepared, isolation) in admissions {
            match self.new_entry(request, role, prepared, isolation) {
                Ok(entry) => entries.push(entry),
                Err(error) => return Err(rollback(entries, error)),
            }
        }
        let audit_length = self.0.audit.borrow().len();
        let ids = entries
            .iter()
            .map(|entry| self.insert(entry, AuditKind::Spawn))
            .collect::<Vec<_>>();
        if let Err(error) = self.flush_checkpoint() {
            self.0
                .entries
                .borrow_mut()
                .retain(|id, _| !ids.contains(id));
            self.0.audit.borrow_mut().truncate(audit_length);
            return Err(rollback(entries, error));
        }
        for entry in entries {
            let (agent_id, role, parent_id) = {
                let state = entry.state.borrow();
                (
                    state.id,
                    state.prepared.config.role.clone(),
                    state.request.parent_id,
                )
            };
            self.launch(entry);
            self.emit(FleetEvent::Spawned {
                agent_id,
                role,
                parent_id,
            });
        }
        Ok(ids)
    }

    fn plan_fan_out(&self, requests: Vec<SpawnRequest>) -> Result<Vec<Admission>, FleetError> {
        let mut admissions: Vec<Admission> = Vec::with_capacity(requests.len());
        for request in requests {
            let (role, prepared) = self.prepare(&request, true)?;
            let mut isolation = request.isolation.unwrap_or(role.isolation);
            if role.isolation == IsolationMode::Worktree {
                isolation = IsolationMode::Worktree;
            }
            if isolation == IsolationMode::Shared
                && self.has_shared_conflict(None, &prepared.config.write_scope)
            {
                isolation = IsolationMode::Worktree;
            }
            admissions.push((request, role, prepared, isolation));
        }
        let conflicting = admissions
            .iter()
            .enumerate()
            .map(|(index, (_, _, candidate, isolation))| {
                *isolation == IsolationMode::Shared
                    && admissions
                        .iter()
                        .enumerate()
                        .any(|(other_index, (_, _, other, mode))| {
                            index != other_index
                                && *mode == IsolationMode::Shared
                                && overlaps(
                                    &candidate.config.write_scope,
                                    &other.config.write_scope,
                                )
                        })
            })
            .collect::<Vec<_>>();
        for ((_, _, _, isolation), conflict) in admissions.iter_mut().zip(conflicting) {
            if conflict {
                *isolation = IsolationMode::Worktree;
            }
        }
        Ok(admissions)
    }

    pub fn list(&self) -> Vec<AgentTree> {
        let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for entry in self.0.entries.borrow().values() {
            let snapshot = entry.snapshot();
            groups.entry(snapshot.parent_id).or_default().push(snapshot);
        }
        tree(None, &mut groups)
    }
    /// Returns the current status, configuration revision, and usage for one agent.
    pub fn inspect(&self, agent: AgentId) -> Result<AgentSnapshot, FleetError> {
        Ok(self.entry(agent)?.snapshot())
    }

    pub fn read(&self, agent: AgentId) -> Result<FleetRead, FleetError> {
        Ok(self.entry(agent)?.state.borrow().read.clone())
    }

    pub fn audit(&self) -> Vec<FleetAuditEvent> {
        self.0.audit.borrow().clone()
    }

    /// Wait for a terminal or user-paused state.
    pub async fn wait(&self, agent: AgentId) -> Result<AgentSnapshot, FleetError> {
        let entry = self.entry(agent)?;
        Ok(entry.wait_idle().await)
    }

    fn prepare(
        &self,
        request: &SpawnRequest,
        active_parent: bool,
    ) -> Result<(RoleDefinition, PreparedRole), FleetError> {
        if request.task.trim().is_empty() {
            return Err(FleetError::Invalid("agent task must not be empty".into()));
        }
        batch_read::reject_child(self, request)?;
        if let Some(parent) = request.parent_id
            && self.entry(parent)?.state.borrow().request.work_uid != request.work_uid
        {
            return Err(FleetError::Permission(
                "A child must belong to its parent's Work.".into(),
            ));
        }
        let parent = self.parent_authority(request.parent_id, active_parent)?;
        let role = self
            .0
            .registry
            .borrow_mut()
            .get(&request.role)
            .ok_or_else(|| FleetError::UnknownRole(request.role.clone()))?;
        let prepared = prepare_role(&role, &parent, request)?;
        Ok((role, prepared))
    }

    fn parent_authority(
        &self,
        parent: Option<AgentId>,
        active: bool,
    ) -> Result<FleetAuthority, FleetError> {
        let Some(parent) = parent else {
            return Ok(self.0.authority.clone());
        };
        let mut next = Some(parent);
        let mut depth = 1;
        while let Some(ancestor) = next {
            depth += 1;
            if depth > MAX_AGENT_DEPTH {
                return Err(FleetError::Invalid(
                    "fleet delegation depth limit exceeded".into(),
                ));
            }
            next = self.entry(ancestor)?.state.borrow().request.parent_id;
        }
        let entry = self.entry(parent)?;
        let state = entry.state.borrow();
        if active && state.status != AgentStatus::Running {
            return Err(bad_status("delegate", state.status));
        }
        let config = &state.prepared.config;
        Ok(FleetAuthority {
            issuer: parent.to_string(),
            model: config.model.clone(),
            thinking: config.thinking.clone(),
            rules: agent_authority(config, &state.prepared.ceiling),
        })
    }

    fn entry(&self, id: AgentId) -> Result<AgentEntry, FleetError> {
        self.0
            .entries
            .borrow()
            .get(&id)
            .cloned()
            .ok_or(FleetError::UnknownAgent(id))
    }

    fn new_entry(
        &self,
        request: SpawnRequest,
        role: RoleDefinition,
        prepared: PreparedRole,
        isolation: IsolationMode,
    ) -> Result<AgentEntry, FleetError> {
        let id = AgentId::new_v4();
        let workspace = if isolation == IsolationMode::Shared {
            None
        } else {
            Some(self.create_isolation(id, isolation)?)
        };
        Ok(AgentEntry::new(
            id,
            request,
            role,
            prepared,
            workspace,
            &self.0.workspace,
        ))
    }

    fn create_isolation(
        &self,
        id: AgentId,
        isolation: IsolationMode,
    ) -> Result<IsolatedWorkspace, FleetError> {
        let options = IsolationOptions {
            id: Some(format!("fleet-{id}")),
            ..self.0.isolation_options.clone()
        };
        let workspace = create_workspace(isolation, &self.0.workspace, &options)?;
        if let Err(err) = workspace.retain() {
            let _ = workspace.cleanup();
            return Err(err.into());
        }
        Ok(workspace)
    }

    fn has_shared_conflict(&self, except: Option<AgentId>, scope: &[String]) -> bool {
        self.0.entries.borrow().values().any(|entry| {
            let state = entry.state.borrow();
            Some(state.id) != except
                && !state.status.is_terminal()
                && state.workspace.is_none()
                && overlaps(scope, &state.prepared.config.write_scope)
        })
    }

    fn insert(&self, entry: &AgentEntry, kind: AuditKind) -> AgentId {
        let id = entry.state.borrow().id;
        self.0.entries.borrow_mut().insert(id, entry.clone());
        self.record(entry, kind, None);
        id
    }

    fn record(&self, entry: &AgentEntry, kind: AuditKind, message: Option<FleetMessage>) {
        let state = entry.state.borrow();
        self.0.audit.borrow_mut().push(FleetAuditEvent {
            agent_id: state.id,
            agent_revision: state.revision,
            kind,
            message,
        });
    }

    fn launch(&self, entry: AgentEntry) {
        let (generation, cancel) = {
            let mut state = entry.state.borrow_mut();
            state.generation += 1;
            state.cancel = CancellationToken::new();
            state.stop = None;
            state.status = AgentStatus::Running;
            state.started = Some(Instant::now());
            (state.generation, state.cancel.clone())
        };
        let fleet = Rc::downgrade(&self.0);
        let context = FleetContext {
            entry: entry.clone(),
            generation,
            cancel: cancel.clone(),
            fleet: fleet.clone(),
        };
        let executor = self.0.executor.clone();
        let tasks = self.tasks();
        let lease = self
            .0
            .durability
            .borrow()
            .as_ref()
            .map(|durability| durability.lease.clone());
        entry.changed.notify_waiters();
        tokio::task::spawn_local(async move {
            let _lease = lease;
            let outcome = {
                let run = std::panic::AssertUnwindSafe(async { executor.run(context).await })
                    .catch_unwind()
                    .map(|result| {
                        result.unwrap_or_else(|_| {
                            Err(FleetError::Executor("agent executor panicked".into()))
                        })
                    });
                tokio::pin!(run);
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        if executor.drains_on_cancel() {
                            tokio::time::timeout(CANCEL_DRAIN, &mut run).await.ok()
                        } else {
                            None
                        }
                    },
                    outcome = &mut run => Some(outcome),
                }
            };
            finalize(&entry, &tasks, outcome);
            if let Some(fleet) = fleet.upgrade() {
                let fleet = Fleet(fleet);
                let (agent_id, status, agent_revision) = {
                    let state = entry.state.borrow();
                    (state.id, state.status, state.revision)
                };
                fleet.settle_terminal(agent_id);
                let _ = fleet.flush_checkpoint();
                if status.is_terminal() {
                    fleet.emit(FleetEvent::Completed { agent_id, status });
                } else {
                    fleet.emit(FleetEvent::StatusChanged {
                        agent_id,
                        status,
                        agent_revision,
                    });
                }
            }
        });
    }
}

type Admission = (SpawnRequest, RoleDefinition, PreparedRole, IsolationMode);

mod entry;

fn tree(
    parent: Option<AgentId>,
    groups: &mut BTreeMap<Option<AgentId>, Vec<AgentSnapshot>>,
) -> Vec<AgentTree> {
    groups
        .remove(&parent)
        .unwrap_or_default()
        .into_iter()
        .map(|agent| {
            let children = tree(Some(agent.agent_id), groups);
            AgentTree { agent, children }
        })
        .collect()
}

fn rollback(entries: Vec<AgentEntry>, error: FleetError) -> FleetError {
    let mut failures = Vec::new();
    for entry in entries {
        if let Some(workspace) = &entry.state.borrow().workspace
            && let Err(err) = workspace.cleanup()
        {
            failures.push(err.to_string());
        }
    }
    if failures.is_empty() {
        error
    } else {
        FleetError::Invalid(format!(
            "{error}; worktree rollback failed: {}",
            failures.join(", ")
        ))
    }
}

fn bad_status(operation: &str, status: AgentStatus) -> FleetError {
    FleetError::Invalid(format!("cannot {operation} while agent is {status:?}"))
}
