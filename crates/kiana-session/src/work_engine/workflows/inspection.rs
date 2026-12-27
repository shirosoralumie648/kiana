//! Read workflow definitions, status and checkpoints without dispatching a worker.

use super::*;

/// A read-only run projection. Inspecting it never acquires execution leases,
/// approves gates, or restarts a node after a Host restart.
pub struct WorkflowInspection {
    pub run_id: String,
    pub work_uid: Option<WorkUid>,
    pub snapshot: crate::workflow::WorkflowSnapshot,
    pub budget: Option<crate::work_pm_v2::WorkBudgetStatus>,
    pub strategy: Option<WorkStrategy>,
    /// None if the Fleet checkpoint could not be inspected. An empty list
    /// means there were no recorded worker bindings for this run.
    pub activity: Option<crate::fleet::WorkflowActivity>,
}

impl WorkEngine {
    /// Stream saved runs to avoid retaining every graph or reading it twice.
    pub(super) fn visit_runs(
        &self,
        mut visit: impl FnMut(String, SavedRun),
    ) -> Result<(), WorkEngineError> {
        for id in storage::list(&self.run_directory()?, ".json")? {
            if !valid_id(&id) {
                continue;
            }
            let saved = self.load_run(&id)?;
            if self.require_saved_owner(&id, &saved).is_ok() {
                visit(id, saved);
            }
        }
        Ok(())
    }

    /// Lists runs visible to the current session and conversation.
    pub fn workflow_runs(&self) -> Result<Vec<String>, WorkEngineError> {
        let mut visible = Vec::new();
        self.visit_runs(|id, _| visible.push(id))?;
        Ok(visible)
    }

    /// A workflow definition can have independent runs in Agent, Work A and
    /// Work B. Resolve by session and owner before selecting the latest run.
    pub fn latest_workflow_run(
        &self,
        definition_id: &str,
        work: Option<&WorkUid>,
    ) -> Result<Option<String>, WorkEngineError> {
        let mut latest = None;
        self.visit_runs(|id, saved| {
            if saved.definition.get("id").and_then(Value::as_str) == Some(definition_id)
                && saved.work_uid.as_ref() == work
            {
                latest = latest.take().max(Some((saved.created_at_ms, id)));
            }
        })?;
        Ok(latest.map(|(_, id)| id))
    }

    pub fn inspect_workflow(&self, run_id: &str) -> Result<WorkflowInspection, WorkEngineError> {
        let saved = self.load_run(run_id)?;
        self.require_saved_owner(run_id, &saved)?;
        let snapshot = self.workflow_snapshot(run_id)?;
        let budget = saved
            .work_uid
            .as_ref()
            .map(|uid| -> Result<_, WorkEngineError> {
                let path = self.project_path(uid)?;
                if let Some(project) = LIVE_PROJECTS
                    .with_borrow(|projects| projects.get(&path).and_then(WeakWorkProject::upgrade))
                {
                    return Ok(project.budget()?);
                }
                Ok(WorkProject::saved_budget(
                    &path,
                    uid,
                    &self.authority().issuer,
                )?)
            })
            .transpose()?;
        let activity = self.run_activity(run_id, saved.work_uid.as_ref()).ok();
        Ok(WorkflowInspection {
            run_id: run_id.to_owned(),
            work_uid: saved.work_uid,
            snapshot,
            budget,
            activity,
            strategy: saved.governance.and_then(|governance| governance.strategy),
        })
    }

    fn run_activity(
        &self,
        id: &str,
        work: Option<&WorkUid>,
    ) -> Result<crate::fleet::WorkflowActivity, WorkEngineError> {
        let durable_id = sha256_hex(self.session.session_id().as_bytes());
        let key = if self.is_ephemeral() {
            (self.root()?, format!("ephemeral:{durable_id}"))
        } else {
            (self.storage()?, durable_id)
        };
        let live = crate::work_engine::FLEETS
            .with_borrow(|fleets| fleets.get(&key).and_then(|weak| weak.upgrade()));
        if let Some(fleet) = live {
            return Ok(fleet.workflow_activity(id, work));
        }
        if self.is_ephemeral() {
            return Ok(Default::default());
        }
        Ok(Fleet::saved_workflow_activity(
            &key.0,
            &key.1,
            &self.root()?,
            id,
            work,
        )?)
    }

    /// Reads the status of a live or recorded workflow run.
    pub fn workflow_status(&self, id: &str) -> Result<WorkflowStatus, WorkEngineError> {
        let (id, saved) = self.find_run(id)?;
        if saved.cancelled {
            return Ok(WorkflowStatus::Failed {
                node_id: id,
                message: "workflow run cancelled".into(),
            });
        }
        if let Some((_, run)) = self.live_run(&id)? {
            return Ok(run.status());
        }
        let run = self.restore_run(&id, saved, Rc::new(InspectOnly))?;
        Ok(run.inspect_status()?)
    }

    /// Resolve an exact run or the latest visible run of a named definition.
    /// The snapshot path checks ownership again before returning review text.
    pub fn inspect_workflow_status(
        &self,
        name: &str,
    ) -> Result<crate::workflow::WorkflowSnapshot, WorkEngineError> {
        let (id, _) = self.find_run(name)?;
        self.workflow_snapshot(&id)
    }

    /// Read the saved or live graph and checkpoints by run ID without acquiring
    /// execution ownership, resuming a paused run or dispatching work.
    pub fn workflow_snapshot(
        &self,
        id: &str,
    ) -> Result<crate::workflow::WorkflowSnapshot, WorkEngineError> {
        let saved = self.load_run(id)?;
        self.require_saved_owner(id, &saved)?;
        let cancelled = saved.cancelled;
        let run = match self.live_run(id)? {
            Some((_, run)) => run,
            None => {
                let restored = self.restore_run(id, saved, Rc::new(InspectOnly))?;
                restored.inspect_status()?;
                restored
            }
        };
        let mut snapshot = run.snapshot()?;
        if cancelled {
            let node_id = match &snapshot.status {
                WorkflowStatus::Running { node_id } | WorkflowStatus::Failed { node_id, .. } => {
                    node_id.clone()
                }
                WorkflowStatus::AwaitingHuman(gate) => gate.node_id.clone(),
                _ => snapshot
                    .completed
                    .last()
                    .cloned()
                    .unwrap_or_else(|| id.to_string()),
            };
            snapshot.status = WorkflowStatus::Failed {
                node_id,
                message: "workflow run cancelled".into(),
            };
            snapshot.gate_target = None;
        }
        Ok(snapshot)
    }

    /// Returns the governed Work identifier attached to the run, when present.
    pub fn workflow_work_uid(&self, id: &str) -> Result<Option<WorkUid>, WorkEngineError> {
        self.find_run(id).map(|(_, saved)| saved.work_uid)
    }
}

struct InspectOnly;

#[async_trait::async_trait(?Send)]
impl WorkflowHost for InspectOnly {
    async fn agent(&self, _: AgentInvocation) -> Result<Value, String> {
        Err("workflow inspection cannot execute nodes".into())
    }

    async fn command(&self, _: CommandInvocation) -> Result<CommandOutput, String> {
        Err("workflow inspection cannot execute nodes".into())
    }
}
