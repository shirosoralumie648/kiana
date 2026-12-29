//! Persist fleet lifecycle, configuration, mail and tasks with durable checkpoints.

use crate::work_engine::storage::{WorkLease, try_lease};
use std::fs;
use std::path::Path;

use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use serde::{Deserialize, Serialize};

use super::authority::agent_authority;
use super::*;

const NODE: &str = "fleet-state";
const VERSION: u32 = 3;
const NORMAL_VERSION: u32 = 2;
const SUPPORTED_VERSION_MIN: u32 = 1;

pub(super) struct Durability {
    store: WorkflowCheckpointStore,
    run_id: String,
    revision: u64,
    pub(super) error: Option<String>,
    pub(super) lease: Rc<WorkLease>,
}

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    version: u32,
    workspace: PathBuf,
    agents: Vec<SavedAgent>,
    tasks: Vec<FleetTask>,
    audit: Vec<FleetAuditEvent>,
    #[serde(default)]
    deliveries: super::delivery::DeliveryLog,
}

#[derive(Deserialize, Serialize)]
struct SavedAgent {
    snapshot: AgentSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<activity::Binding>,
    request: SpawnRequest,
    role: RoleDefinition,
    config: AgentConfiguration,
    stop: Option<StopRequest>,
    mailbox: VecDeque<FleetMessage>,
    message_hop: u8,
    read: FleetRead,
    handoff: Option<HandoffSnapshot>,
}

impl Fleet {
    /// Inspect saved dispatch evidence without acquiring a writer lease,
    /// adopting a worktree, or resuming an interrupted agent.
    pub(crate) fn saved_workflow_activity(
        directory: &Path,
        durable_id: &str,
        workspace: &Path,
        run: &str,
        work: Option<&crate::work_d0::WorkUid>,
    ) -> Result<WorkflowActivity, FleetError> {
        let path = directory.join("fleet");
        if !path.try_exists()? {
            return Ok(WorkflowActivity::default());
        }
        let store = WorkflowCheckpointStore::new(path);
        let Some(record) = store.load(durable_id, NODE).map_err(durable_error)? else {
            return Ok(WorkflowActivity::default());
        };
        let checkpoint: Checkpoint =
            serde_json::from_value(record.artifact).map_err(durable_error)?;
        if !(SUPPORTED_VERSION_MIN..=VERSION).contains(&checkpoint.version)
            || checkpoint.workspace != workspace
        {
            return Err(durable_error(
                "checkpoint version or owning workspace does not match",
            ));
        }
        Ok(WorkflowActivity::recent(
            checkpoint.agents.into_iter().filter_map(|row| {
                let binding = row.binding?;
                let mut snapshot = row.snapshot;
                if snapshot.work_uid != row.request.work_uid
                    || !binding.matches(run, work, snapshot.work_uid.as_ref())
                {
                    return None;
                }
                if !snapshot.status.is_terminal() {
                    snapshot.status = AgentStatus::Paused;
                    snapshot.needs_approval = false;
                }
                Some(binding.project(
                    snapshot,
                    row.config.max_budget_usd,
                    binding.requests.clone(),
                ))
            }),
        ))
    }

    /// Attach a host-owned checkpoint directory before spawning agents. A previous
    /// process's in-flight agents reopen paused and resume only on explicit request.
    pub fn attach_durable(&self, directory: &Path, run_id: &str) -> Result<(), FleetError> {
        if self.0.durability.borrow().is_some()
            || !self.0.entries.borrow().is_empty()
            || !self.0.tasks.list().is_empty()
        {
            return Err(FleetError::Invalid(
                "attach fleet durability before creating agents or tasks".into(),
            ));
        }
        if run_id.is_empty()
            || run_id.len() > 96
            || !run_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(FleetError::Invalid("invalid durable fleet run ID".into()));
        }
        let directory = directory.join("fleet");
        fs::create_dir_all(&directory)?;
        let lease = try_lease(&directory.join(format!("{run_id}.lease"))).map_err(durable_error)?;
        let store = WorkflowCheckpointStore::new(directory);
        let mut revision = 0;
        if let Some(record) = store.load(run_id, NODE).map_err(durable_error)? {
            let checkpoint: Checkpoint =
                serde_json::from_value(record.artifact).map_err(durable_error)?;
            self.restore(checkpoint)?;
            revision = record.graph_revision;
        }
        *self.0.durability.borrow_mut() = Some(Durability {
            store,
            run_id: run_id.to_owned(),
            revision,
            error: None,
            lease: Rc::new(lease),
        });
        Ok(())
    }

    /// Retry a failed checkpoint write and capture the latest execution progress.
    pub fn flush_checkpoint(&self) -> Result<(), FleetError> {
        let mut durability = self.0.durability.borrow_mut();
        let Some(durability) = durability.as_mut() else {
            return Ok(());
        };
        let result = self.save(durability);
        durability.error = result.as_ref().err().map(ToString::to_string);
        result
    }

    /// Returns the most recent checkpoint write failure, if present.
    pub fn checkpoint_error(&self) -> Option<String> {
        self.0
            .durability
            .borrow()
            .as_ref()
            .and_then(|durability| durability.error.clone())
    }

    fn save(&self, durability: &mut Durability) -> Result<(), FleetError> {
        let revision = durability
            .revision
            .checked_add(1)
            .ok_or_else(|| durable_error("revision overflow"))?;
        let agents: Vec<SavedAgent> = self
            .0
            .entries
            .borrow()
            .values()
            .map(|entry| SavedAgent::capture(entry, self))
            .collect();
        let version = if agents.iter().any(|agent| agent.request.batch_read_required) {
            VERSION
        } else {
            NORMAL_VERSION
        };
        let checkpoint = Checkpoint {
            version,
            workspace: fs::canonicalize(&self.0.workspace)?,
            agents,
            tasks: self.0.tasks.list(),
            audit: self.audit(),
            deliveries: self.0.deliveries.borrow().clone(),
        };
        let artifact = serde_json::to_value(checkpoint).map_err(durable_error)?;
        durability
            .store
            .save(&durability.run_id, NODE, revision, &artifact)
            .map_err(durable_error)?;
        durability.revision = revision;
        Ok(())
    }

    fn restore(&self, checkpoint: Checkpoint) -> Result<(), FleetError> {
        let workspace = fs::canonicalize(&self.0.workspace)?;
        if !(SUPPORTED_VERSION_MIN..=VERSION).contains(&checkpoint.version)
            || checkpoint.workspace != workspace
        {
            return Err(durable_error(
                "checkpoint version or owning workspace does not match",
            ));
        }
        validate_ancestry(&checkpoint.agents)?;
        let Checkpoint {
            agents,
            tasks,
            audit,
            mut deliveries,
            ..
        } = checkpoint;
        let mut entries = BTreeMap::new();
        for agent in agents {
            let fallback = agent.restore(&workspace, &self.0.authority)?;
            let id = fallback.state.borrow().id;
            entries.insert(id, fallback);
        }
        deliveries.reconcile_restored(&mut entries, crate::approval_broker::now_ms());
        self.0.tasks.replace(tasks);
        for entry in entries.values() {
            let state = entry.state.borrow();
            if state.status.is_terminal() {
                self.0.tasks.release(state.id);
            }
        }
        *self.0.entries.borrow_mut() = entries;
        *self.0.audit.borrow_mut() = audit;
        *self.0.deliveries.borrow_mut() = deliveries;
        let terminal: Vec<AgentId> = self
            .0
            .entries
            .borrow()
            .values()
            .filter_map(|entry| {
                let state = entry.state.borrow();
                state.status.is_terminal().then_some(state.id)
            })
            .collect();
        for agent in terminal {
            self.settle_terminal(agent);
        }
        Ok(())
    }
}

impl SavedAgent {
    fn capture(entry: &AgentEntry, fleet: &Fleet) -> Self {
        let snapshot = entry.snapshot();
        let state = entry.state.borrow();
        let mut binding = state.binding.clone();
        if let Some(binding) = binding.as_mut()
            && let Some(requests) = fleet.requests(snapshot.agent_id)
        {
            binding.requests = Some(requests);
        }
        Self {
            snapshot,
            binding,
            request: state.request.clone(),
            role: state.role.clone(),
            config: state.prepared.config.clone(),
            stop: state.stop,
            mailbox: state.mailbox.clone(),
            message_hop: state.message_hop,
            read: state.read.clone(),
            handoff: state.handoff.clone(),
        }
    }

    fn restore(self, root: &Path, authority: &FleetAuthority) -> Result<AgentEntry, FleetError> {
        let snapshot = self.snapshot;
        if snapshot.work_uid != self.request.work_uid {
            return Err(FleetError::Invalid(
                "Restored worker and request disagree about their Work.".into(),
            ));
        }
        let had_worktree = snapshot.worktree.is_some();
        let workspace = match snapshot.worktree {
            Some(path) if path.exists() => {
                let adopted = crate::subagent::isolation::adopt_workspace(&path)
                    .filter(|worktree| {
                        worktree.root() == path && worktree.ownership().original_root == root
                    })
                    .ok_or_else(|| durable_error(format!("could not adopt worktree {path:?}")))?;
                adopted.retain()?;
                Some(adopted)
            }
            _ => None,
        };
        let prepared = PreparedRole {
            ceiling: agent_authority(&self.config, &authority.rules),
            config: self.config,
        };
        let entry = AgentEntry::new(
            snapshot.agent_id,
            self.request,
            self.role,
            prepared,
            workspace,
            root,
        );
        let mut state = entry.state.borrow_mut();
        state.restored = true;
        state.binding = self.binding;
        state.revision = snapshot.agent_revision;
        state.tokens = snapshot.tokens;
        state.cost = snapshot.cost_usd;
        state.elapsed = Duration::from_millis(snapshot.elapsed_ms);
        state.read = self.read;
        state.handoff = self.handoff;
        state.mailbox = self.mailbox;
        state.message_hop = self.message_hop;
        state.effective_thinking = snapshot.effective_thinking;
        state.status = match self.stop {
            Some(StopRequest::Cancel(policy)) => {
                cleanup(&mut state, policy);
                AgentStatus::Cancelled
            }
            Some(StopRequest::Budget) => {
                state.record_failure("agent budget exhausted".into());
                AgentStatus::Failed
            }
            _ if snapshot.status.is_terminal() => snapshot.status,
            _ if state.workspace.is_none() && had_worktree => {
                state.record_failure("worktree missing during fleet recovery".into());
                AgentStatus::Failed
            }
            _ => AgentStatus::Paused,
        };
        drop(state);
        Ok(entry)
    }
}

fn validate_ancestry(agents: &[SavedAgent]) -> Result<(), FleetError> {
    let parents = agents
        .iter()
        .map(|agent| (agent.snapshot.agent_id, agent.snapshot.parent_id))
        .collect::<BTreeMap<_, _>>();
    if parents.len() != agents.len() {
        return Err(durable_error("duplicate agent IDs"));
    }
    for &id in parents.keys() {
        let mut next = Some(id);
        for _ in 0..MAX_AGENT_DEPTH {
            let Some(id) = next else { break };
            next = *parents
                .get(&id)
                .ok_or_else(|| durable_error("unknown parent"))?;
        }
        if next.is_some() {
            return Err(durable_error("invalid agent ancestry"));
        }
    }
    Ok(())
}

fn durable_error(error: impl std::fmt::Display) -> FleetError {
    FleetError::Durability(error.to_string())
}
