//! Work packages delegate execution to AF-S2 Fleet with an AF-S1 charter.

use crate::fleet::{
    AgentId, AgentSnapshot, AgentStatus, CancelPolicy, Fleet, FleetRead, SpawnRequest,
    WorkflowOutputRetry, scope,
};
use crate::role_charter::RoleCharter;
use crate::subagent::IsolationMode;

use super::project::{blocked, invalid};
use super::roles::WorkerRole;
use super::{ChangeRequest, PlanRevision, WorkActor, WorkProject, WorkProjectError};

/// A chartered worker task with a budget and optional isolation choice.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkPackage {
    pub charter: RoleCharter,
    pub task: String,
    pub max_budget_usd: f64,
    pub isolation: Option<IsolationMode>,
}

/// Cancel any outstanding Fleet workers when a governing future is dropped.
pub struct ActiveFleetAgents {
    fleet: Fleet,
    ids: Vec<AgentId>,
}

impl ActiveFleetAgents {
    /// Tracks Fleet workers for cancellation if the governing operation is dropped.
    pub fn new(fleet: Fleet, ids: Vec<AgentId>) -> Self {
        Self { fleet, ids }
    }
}

impl Drop for ActiveFleetAgents {
    fn drop(&mut self) {
        for &id in &self.ids {
            if self
                .fleet
                .inspect(id)
                .is_ok_and(|snapshot| !snapshot.status.is_terminal())
            {
                let _ = self.fleet.request_cancel(id, CancelPolicy::Retain);
            }
        }
    }
}

impl WorkProject {
    /// Checks whether the handle tracks the specified Fleet worker.
    pub fn owns_agent(&self, id: AgentId) -> bool {
        self.0.state.borrow().budget.owns(id)
    }

    /// Reserves budget and starts a worker within the frozen plan and charter.
    pub async fn dispatch(
        &self,
        actor: WorkActor,
        package: WorkPackage,
    ) -> Result<AgentId, WorkProjectError> {
        Ok(self.dispatch_batch(actor, vec![package]).await?.remove(0))
    }

    /// Transfer a Work's retained worktree through Fleet with a fresh authorized budget.
    pub async fn handoff(
        &self,
        actor: WorkActor,
        source: AgentId,
        package: WorkPackage,
    ) -> Result<AgentId, WorkProjectError> {
        let revision = self.dispatch_revision()?;
        {
            let state = self.0.state.borrow();
            if !state.budget.owns(source) || !state.agent_charters.contains_key(&source) {
                return Err(blocked(
                    "handoff requires a worker from the caller's current Work plan",
                ));
            }
        }
        let request = self.prepare_request(actor, revision, &package)?;
        let charter = projected_charter(&request, &package)?;
        let hold = self.hold_budget(revision, &[package.max_budget_usd])?;
        let id = self.0.fleet.handoff(source, request).await?;
        self.register_workers(revision, hold, &[id], vec![charter])?;
        Ok(id)
    }

    /// Inspect Fleet readback and register the worker's frozen-interface report.
    pub async fn collect(
        &self,
        actor: WorkActor,
        id: AgentId,
    ) -> Result<(AgentSnapshot, FleetRead), WorkProjectError> {
        let WorkActor::MasterPm = actor;
        if !self.owns_agent(id) {
            return Err(blocked("worker is outside the caller's delegated Work"));
        }
        let snapshot = self.0.fleet.wait(id).await?;
        let read = self.0.fleet.read(id)?;
        if snapshot.status == AgentStatus::Completed
            && let Some(report) = read
                .output
                .as_ref()
                .and_then(|value| value.get("change_request"))
        {
            crate::workflow::mark_workflow_may_write();
            let request: ChangeRequest = serde_json::from_value(report.clone())
                .map_err(|error| invalid(format!("worker change request: {error}")))?;
            self.request_worker_change(id, request)?;
        } else {
            self.save_worker_budget()?;
        }
        Ok((snapshot, read))
    }

    pub(super) async fn dispatch_batch(
        &self,
        actor: WorkActor,
        packages: Vec<WorkPackage>,
    ) -> Result<Vec<AgentId>, WorkProjectError> {
        self.dispatch_batch_inner(actor, packages, None).await
    }

    pub(super) async fn dispatch_workflow_batch(
        &self,
        packages: Vec<WorkPackage>,
        outputs: Vec<WorkflowOutputRetry>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<AgentId>, WorkProjectError> {
        self.dispatch_batch_inner(WorkActor::MasterPm, packages, Some((outputs, cancel)))
            .await
    }

    async fn dispatch_batch_inner(
        &self,
        actor: WorkActor,
        packages: Vec<WorkPackage>,
        workflow: Option<(
            Vec<WorkflowOutputRetry>,
            &tokio_util::sync::CancellationToken,
        )>,
    ) -> Result<Vec<AgentId>, WorkProjectError> {
        let revision = self.dispatch_revision()?;
        let limits: Vec<_> = packages
            .iter()
            .map(|package| package.max_budget_usd)
            .collect();
        let mut requests = packages
            .iter()
            .map(|package| self.prepare_request(actor, revision, package))
            .collect::<Result<Vec<_>, _>>()?;
        let charters = requests
            .iter()
            .zip(&packages)
            .map(|(request, package)| projected_charter(request, package))
            .collect::<Result<Vec<_>, WorkProjectError>>()?;
        let hold = self.hold_budget(revision, &limits)?;
        // AF-S2 admits every member before launch. No Work-owned worker loop.
        let ids = if let Some((outputs, cancel)) = workflow {
            let retries = outputs
                .iter()
                .map(|output| output.remaining)
                .min()
                .unwrap_or(0);
            for (request, output) in requests.iter_mut().zip(outputs) {
                request.workflow_output = Some(output);
            }
            let ids = self
                .0
                .fleet
                .spawn_workflow(requests, retries, cancel)
                .await?;
            if ids
                .iter()
                .any(|id| !self.0.fleet.workflow_agent_is_read_only(*id))
            {
                crate::workflow::mark_workflow_may_write();
            }
            ids
        } else {
            self.0.fleet.spawn_many(requests).await?
        };
        if let Err(error) = self.register_workers(revision, hold, &ids, charters) {
            crate::workflow::mark_workflow_may_write();
            return Err(error);
        }
        Ok(ids)
    }

    fn register_workers(
        &self,
        revision: PlanRevision,
        hold: super::budget::BudgetHold,
        ids: &[AgentId],
        charters: Vec<RoleCharter>,
    ) -> Result<(), WorkProjectError> {
        let mut active = ActiveFleetAgents::new(self.0.fleet.clone(), ids.to_vec());
        hold.commit(ids.iter().copied().zip(charters))?;
        for &id in ids {
            let project = self.downgrade();
            self.0.fleet.on_terminal(id, move || {
                // A first-pass winner, timeout or cancellation may drop the
                // collector. The durable hold remains conservative on I/O failure.
                if let Some(project) = project.upgrade() {
                    let _ = project.save_worker_budget();
                }
            })?;
        }
        if self.dispatch_revision()? != revision {
            return Err(blocked("Work plan changed while admitting workers"));
        }
        active.ids.clear();
        Ok(())
    }

    pub(super) fn prepare_request(
        &self,
        actor: WorkActor,
        revision: PlanRevision,
        package: &WorkPackage,
    ) -> Result<SpawnRequest, WorkProjectError> {
        let WorkActor::MasterPm = actor;
        let parent = &self.0.authority.rules;
        let mut charter = package.charter.clone();
        let role = match charter.base_template.as_str() {
            "builder" => WorkerRole::Builder,
            "scout" => WorkerRole::Scout,
            "reviewer" => WorkerRole::Reviewer,
            _ => return Err(invalid("use a Work builder, scout, or reviewer package")),
        };
        if package.task.trim().is_empty() {
            return Err(invalid("work package task is empty"));
        }
        if charter
            .overrides
            .max_budget_usd
            .is_some_and(|cap| package.max_budget_usd > cap)
        {
            return Err(WorkProjectError::Budget(
                "package exceeds its signed charter budget".into(),
            ));
        }
        charter.overrides.max_budget_usd = Some(package.max_budget_usd);
        let prepared = role.validate_charter(&charter, &self.0.authority.issuer, parent)?;
        let scope = if role == WorkerRole::Builder {
            charter
                .overrides
                .write_scope
                .clone()
                .ok_or_else(|| invalid("builder must declare its write scope"))?
        } else {
            Vec::new()
        };
        let plan = self.plan().ok_or_else(|| blocked("plan missing"))?;
        for (id, contract) in &plan.interfaces {
            if scopes_conflict(&scope, &contract.protected_paths) {
                return Err(blocked(format!(
                    "write scope would modify frozen interface {id}; submit a Change Request"
                )));
            }
        }
        if !scope::within(&scope, &prepared.authority().write_scope) {
            return Err(blocked("package exceeds its validated scope"));
        }
        charter.overrides.write_scope = Some(scope.clone());
        charter.overrides.permission_mode = Some(prepared.authority().permission_mode);
        charter.overrides.tools = prepared.authority().tools.ids().map(|ids| {
            ids.iter()
                .map(|id| id.raw_name())
                .filter(|name| {
                    role == WorkerRole::Builder
                        || matches!(name.as_str(), "read" | "grep" | "find" | "ls")
                })
                .collect()
        });
        let mut request = SpawnRequest::new(
            &charter.base_template,
            format!(
                "{}\n\nWork plan revision {}. Keep frozen interface signatures unchanged: {:?}. \
             If blocked by a frozen contract, stop and return a JSON change_request with id, \
             plan_revision, rationale, evidence_refs, and proposal (kind: frozen_interface, \
             id, replacement with signature and protected_paths).",
                package.task,
                revision.0,
                plan.interfaces
                    .iter()
                    .map(|(id, value)| (id, &value.signature))
                    .collect::<Vec<_>>(),
            ),
        );
        request.work_uid = Some(self.0.work.clone());
        request.overrides.write_scope = Some(scope);
        request.isolation = package.isolation;
        request.charter = Some(charter);
        Ok(request)
    }
}

fn projected_charter(
    request: &SpawnRequest,
    package: &WorkPackage,
) -> Result<RoleCharter, WorkProjectError> {
    let mut charter = request
        .charter
        .clone()
        .ok_or_else(|| blocked("prepared charter missing"))?;
    charter.issued_by.clone_from(&package.charter.issued_by);
    Ok(charter)
}

fn scopes_conflict(left: &[String], right: &[String]) -> bool {
    left.iter().any(|left| {
        right.iter().any(|right| {
            let left = std::slice::from_ref(left);
            let right = std::slice::from_ref(right);
            scope::within(left, right) || scope::within(right, left)
        })
    })
}
