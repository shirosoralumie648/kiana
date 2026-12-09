//! Validate experimental Sub-PM grants before delegating to the shared Fleet.

use std::cell::RefCell;
use std::collections::BTreeMap;

use kiana_session::fleet::{AgentId, AgentSnapshot, FleetAuthority, FleetRead};
use kiana_session::role_charter::{RoleCharter, RoleCharterAuthority};
use kiana_session::work_d0::{PlanRevision, WorkUid};
use kiana_session::work_pm_v2::{
    FrozenPlan, WorkActor, WorkPackage, WorkPhase, WorkProject, WorkProjectError,
};

use super::change_control::ChangeOrigin;
use super::roles::PmRoleIssuer;
use super::{PmRole, PmV2FeatureGate};

/// An evaluation host issues this capability from its current Work and frozen plan.
pub struct SubPmGrant {
    work: WorkUid,
    project: WorkProject,
    plan: PlanRevision,
    id: String,
    authority: RoleCharterAuthority,
    root_issuer: String,
    workers: RefCell<BTreeMap<AgentId, GrantWorker>>,
    pending: RefCell<BTreeMap<uuid::Uuid, f64>>,
}

struct GrantWorker {
    limit: f64,
    charter: RoleCharter,
}

impl SubPmGrant {
    pub fn issue(
        work: WorkUid,
        project: &WorkProject,
        parent: &FleetAuthority,
        charter: &RoleCharter,
    ) -> Result<Self, WorkProjectError> {
        let plan = project
            .plan()
            .filter(|_| matches!(project.phase(), WorkPhase::Planned | WorkPhase::Executing))
            .ok_or_else(|| blocked("an executable frozen plan is required"))?;
        let prepared = PmV2FeatureGate::M2cSubPm
            .role_definition_with_charter(
                PmRole::SubPm,
                charter,
                PmRoleIssuer {
                    role: PmRole::MasterPm,
                    id: &parent.issuer,
                },
                &parent.rules,
            )?
            .ok_or_else(|| blocked("Sub-PM roles are unavailable"))?;
        let mut authority = prepared.charter.authority().clone();
        // Direct execution is read-only. Child charters draw from the grant's
        // delegated capabilities when the issuing charter did not narrow them.
        if charter.overrides.permission_mode.is_none() {
            authority.permission_mode = parent.rules.permission_mode;
        }
        if charter.overrides.tools.is_none() {
            authority.tools = parent.rules.tools.clone();
        }
        Ok(Self {
            work,
            project: project.clone(),
            plan: plan.revision,
            id: charter.charter_id.clone(),
            authority,
            root_issuer: parent.issuer.clone(),
            workers: RefCell::default(),
            pending: RefCell::default(),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Launch a worker within the grant and the shared Work budget.
    pub async fn dispatch(&self, package: WorkPackage) -> Result<AgentId, WorkProjectError> {
        let plan = self.project.plan().ok_or_else(|| blocked("plan missing"))?;
        let projected = self.prepare_package(&self.work, &plan, package.clone())?;
        let _reservation = self.reserve(package.max_budget_usd)?;
        let id = self
            .project
            .dispatch(WorkActor::MasterPm, projected)
            .await?;
        self.workers.borrow_mut().insert(
            id,
            GrantWorker {
                limit: package.max_budget_usd,
                charter: package.charter,
            },
        );
        Ok(id)
    }

    pub async fn collect(
        &self,
        agent: AgentId,
    ) -> Result<(AgentSnapshot, FleetRead), WorkProjectError> {
        if !self.workers.borrow().contains_key(&agent) {
            return Err(blocked("worker is outside the caller's delegated Work"));
        }
        let plan = self.project.plan().ok_or_else(|| blocked("plan missing"))?;
        if self.plan != plan.revision {
            return Err(blocked("Sub-PM grant belongs to a different Work or plan"));
        }
        self.project.collect(WorkActor::MasterPm, agent).await
    }

    pub fn charters(&self) -> Vec<(AgentId, RoleCharter)> {
        self.workers
            .borrow()
            .iter()
            .map(|(&agent, worker)| (agent, worker.charter.clone()))
            .collect()
    }

    pub fn worker_origin(&self, agent: AgentId) -> Option<ChangeOrigin> {
        self.workers
            .borrow()
            .contains_key(&agent)
            .then(|| ChangeOrigin::Worker {
                agent,
                sub_pm: Some(self.id.clone()),
            })
    }

    fn reserve(&self, budget: f64) -> Result<GrantReservation<'_>, WorkProjectError> {
        let fleet = self.project.fleet();
        let committed = self.workers.borrow().iter().try_fold(
            0.0,
            |total, (&id, worker)| -> Result<_, WorkProjectError> {
                Ok(total + worker.limit.max(fleet.inspect(id)?.cost_usd))
            },
        )?;
        let mut pending = self.pending.borrow_mut();
        let reserved = pending.values().sum::<f64>();
        if self
            .authority
            .max_budget_usd
            .is_some_and(|cap| committed + reserved + budget > cap)
        {
            return Err(WorkProjectError::Budget(
                "dispatch would exceed the Sub-PM's budget".into(),
            ));
        }
        let id = uuid::Uuid::new_v4();
        pending.insert(id, budget);
        Ok(GrantReservation {
            pending: &self.pending,
            id,
        })
    }

    /// Narrow a package for a host that owns its aggregate delegation accounting.
    pub fn prepare_package(
        &self,
        work: &WorkUid,
        plan: &FrozenPlan,
        mut package: WorkPackage,
    ) -> Result<WorkPackage, WorkProjectError> {
        if self.work != *work || plan.revision != self.plan {
            return Err(blocked("Sub-PM grant belongs to a different Work or plan"));
        }
        let charter = &mut package.charter;
        let role = match charter.base_template.as_str() {
            "builder" => PmRole::Builder,
            "scout" => PmRole::Scout,
            "reviewer" => PmRole::Reviewer,
            _ => return Err(blocked("use a Work builder, scout, or reviewer package")),
        };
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
        let prepared = PmV2FeatureGate::M2cSubPm
            .role_definition_with_charter(
                role,
                charter,
                PmRoleIssuer {
                    role: PmRole::SubPm,
                    id: &self.id,
                },
                &self.authority,
            )?
            .ok_or_else(|| blocked("Sub-PM roles are unavailable"))?;
        let authority = prepared.charter.authority();
        charter.overrides.permission_mode = Some(authority.permission_mode);
        charter.overrides.max_turns = authority.max_turns;
        charter.overrides.max_tokens = authority.max_tokens;
        charter.overrides.tools = authority.tools.ids().map(|ids| {
            ids.iter()
                .map(|id| id.raw_name())
                .filter(|name| {
                    role == PmRole::Builder
                        || matches!(name.as_str(), "read" | "grep" | "find" | "ls")
                })
                .collect()
        });
        charter.issued_by.clone_from(&self.root_issuer);
        Ok(package)
    }
}

struct GrantReservation<'a> {
    pending: &'a RefCell<BTreeMap<uuid::Uuid, f64>>,
    id: uuid::Uuid,
}

impl Drop for GrantReservation<'_> {
    fn drop(&mut self) {
        self.pending.borrow_mut().remove(&self.id);
    }
}

fn blocked(message: &str) -> WorkProjectError {
    WorkProjectError::Blocked(message.into())
}
