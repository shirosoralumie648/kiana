//! Evaluate change arbitration over the frozen Work contract.

use std::collections::{BTreeMap, BTreeSet};

use kiana_session::fleet::{AgentId, CancelPolicy, FleetError};
use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentError};
use kiana_session::work_d0::types::{ConfirmationRef, PlanRevision};
use kiana_session::work_pm_v2::{
    ChangeProposal, ChangeRequest, FrozenPlan, WorkProject, WorkProjectError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeOrigin {
    MasterPm,
    SubPm(String),
    Worker {
        agent: AgentId,
        sub_pm: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeStatus {
    PendingMaster,
    PendingUser,
    Approved { revision: PlanRevision },
    Rejected,
    Superseded,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRecord {
    pub request: ChangeRequest,
    pub origin: ChangeOrigin,
    pub status: ChangeStatus,
    pub master_reviewed: bool,
    pub user_confirmation: Option<ConfirmationRef>,
}

/// The host binds a user confirmation to interactive approval before constructing it.
pub enum ChangeApproval {
    MasterPm,
    User(ConfirmationRef),
}

/// A draft plan for evaluating approvals and their effects on saved facts.
pub struct ChangeControl {
    project: WorkProject,
    plan: FrozenPlan,
    goal: GoalContract,
    budget_limit_usd: f64,
    budget_ceiling_usd: Option<f64>,
    changes: BTreeMap<String, ChangeRecord>,
    facts: BTreeMap<String, PlanFact>,
}

struct PlanFact {
    statement: String,
    interfaces: BTreeSet<String>,
    stale_at: Option<PlanRevision>,
}

#[derive(Debug, thiserror::Error)]
pub enum ChangeError {
    #[error(transparent)]
    Work(#[from] WorkProjectError),
    #[error(transparent)]
    Fleet(#[from] FleetError),
    #[error(transparent)]
    Intent(#[from] IntentError),
    #[error("change control is blocked: {0}")]
    Blocked(&'static str),
    #[error("invalid change request: {0}")]
    Invalid(&'static str),
}

impl ChangeControl {
    pub fn for_project(
        project: &WorkProject,
        budget_ceiling_usd: Option<f64>,
    ) -> Result<Self, ChangeError> {
        Ok(Self {
            project: project.clone(),
            plan: project
                .plan()
                .ok_or(ChangeError::Blocked("a plan must be frozen first"))?,
            goal: project.goal(),
            budget_limit_usd: project.budget()?.limit_usd,
            budget_ceiling_usd,
            changes: BTreeMap::new(),
            facts: BTreeMap::new(),
        })
    }

    pub fn plan(&self) -> &FrozenPlan {
        &self.plan
    }

    pub fn goal(&self) -> &GoalContract {
        &self.goal
    }

    pub fn budget_limit_usd(&self) -> f64 {
        self.budget_limit_usd
    }

    pub fn has_pending_change(&self) -> bool {
        self.changes.values().any(|record| {
            matches!(
                record.status,
                ChangeStatus::PendingMaster | ChangeStatus::PendingUser
            )
        })
    }

    pub async fn request_change(
        &mut self,
        origin: ChangeOrigin,
        request: ChangeRequest,
    ) -> Result<ChangeRecord, ChangeError> {
        let record = match self.changes.get(&request.id) {
            Some(record)
                if record.request == request
                    && record.origin == origin
                    && matches!(
                        record.status,
                        ChangeStatus::PendingMaster | ChangeStatus::PendingUser
                    ) =>
            {
                record.clone()
            }
            existing => {
                request.validate(&self.plan, existing.is_some())?;
                if let ChangeOrigin::Worker { agent, .. } = origin
                    && !self.project.owns_agent(agent)
                {
                    return Err(ChangeError::Blocked("worker is outside the governed Work"));
                }
                let record = ChangeRecord {
                    request,
                    origin,
                    status: ChangeStatus::PendingMaster,
                    master_reviewed: false,
                    user_confirmation: None,
                };
                self.changes
                    .insert(record.request.id.clone(), record.clone());
                record
            }
        };
        let fleet = self.project.fleet();
        let active = self.project.agent_charters().into_iter().map(|(agent, _)| {
            let fleet = &fleet;
            async move {
                if !fleet.inspect(agent)?.status.is_terminal() {
                    fleet.cancel(agent, CancelPolicy::Retain).await?;
                }
                Ok::<_, FleetError>(())
            }
        });
        futures::future::join_all(active)
            .await
            .into_iter()
            .collect::<Result<(), _>>()?;
        Ok(record)
    }

    pub fn approve_change(
        &mut self,
        id: &str,
        approval: ChangeApproval,
    ) -> Result<ChangeRecord, ChangeError> {
        let mut record = self
            .changes
            .get(id)
            .cloned()
            .ok_or(ChangeError::Invalid("unknown change request"))?;
        let confirmation = match (&record.status, approval) {
            (ChangeStatus::PendingMaster, ChangeApproval::MasterPm) => {
                record.master_reviewed = true;
                if !matches!(
                    record.request.proposal,
                    ChangeProposal::FrozenInterface { .. }
                ) {
                    record.status = ChangeStatus::PendingUser;
                    self.changes.insert(id.to_owned(), record.clone());
                    return Ok(record);
                }
                None
            }
            (ChangeStatus::PendingUser, ChangeApproval::User(confirmation)) => {
                if confirmation.as_str().trim().is_empty()
                    || self
                        .changes
                        .values()
                        .any(|request| request.user_confirmation.as_ref() == Some(&confirmation))
                {
                    return Err(ChangeError::Invalid(
                        "change approval requires a fresh user confirmation",
                    ));
                }
                Some(confirmation)
            }
            _ => {
                return Err(ChangeError::Blocked(
                    "change approval must follow its escalation path",
                ));
            }
        };
        let fleet = self.project.fleet();
        for (agent, _) in self.project.agent_charters() {
            if !fleet.inspect(agent)?.status.is_terminal() {
                return Err(ChangeError::Blocked(
                    "wait for the affected execution to drain",
                ));
            }
        }
        let revision = record
            .request
            .plan_revision
            .next()
            .ok_or(ChangeError::Blocked("plan revision overflow"))?;
        let affected_interface = match &record.request.proposal {
            ChangeProposal::FrozenInterface { id, replacement } => {
                self.plan.interfaces.insert(id.clone(), replacement.clone());
                Some(id.as_str())
            }
            ChangeProposal::Goal { edit } => {
                let expected = self.goal.revision();
                self.goal.apply_change(IntentChange {
                    expected,
                    confirmation: confirmation
                        .clone()
                        .ok_or(ChangeError::Blocked("user confirmation required"))?,
                    edit: edit.clone(),
                })?;
                None
            }
            ChangeProposal::Budget { limit_usd } => {
                let budget = self.project.budget()?;
                if self
                    .budget_ceiling_usd
                    .is_some_and(|ceiling| *limit_usd > ceiling)
                    || *limit_usd < budget.spent_usd + budget.reserved_usd
                {
                    return Err(ChangeError::Blocked(
                        "budget is outside the Work's allowed limits",
                    ));
                }
                self.budget_limit_usd = *limit_usd;
                None
            }
        };
        self.plan.revision = revision;
        for fact in self.facts.values_mut() {
            if affected_interface.is_none_or(|id| fact.interfaces.contains(id)) {
                fact.stale_at.get_or_insert(revision);
            }
        }
        for previous in self.changes.values_mut() {
            if matches!(
                previous.status,
                ChangeStatus::PendingMaster | ChangeStatus::PendingUser
            ) {
                previous.status = ChangeStatus::Superseded;
            }
        }
        record.status = ChangeStatus::Approved { revision };
        record.user_confirmation = confirmation;
        self.changes.insert(id.to_owned(), record.clone());
        Ok(record)
    }

    pub fn reject_change(&mut self, id: &str, approval: ChangeApproval) -> Result<(), ChangeError> {
        let record = self
            .changes
            .get_mut(id)
            .ok_or(ChangeError::Invalid("unknown change request"))?;
        match (&record.status, approval) {
            (ChangeStatus::PendingMaster, ChangeApproval::MasterPm)
            | (ChangeStatus::PendingUser, ChangeApproval::User(_)) => {
                record.status = ChangeStatus::Rejected;
            }
            _ => {
                return Err(ChangeError::Blocked(
                    "change rejection must follow its escalation path",
                ));
            }
        }
        Ok(())
    }

    pub fn changes(&self) -> Vec<ChangeRecord> {
        self.changes.values().cloned().collect()
    }

    pub fn record_fact(
        &mut self,
        id: String,
        statement: String,
        interfaces: BTreeSet<String>,
    ) -> Result<(), ChangeError> {
        if self.has_pending_change() {
            return Err(ChangeError::Blocked("wait for change control"));
        }
        if id.trim().is_empty()
            || statement.trim().is_empty()
            || interfaces
                .iter()
                .any(|interface| !self.plan.interfaces.contains_key(interface))
        {
            return Err(ChangeError::Invalid(
                "fact requires an ID, statement, and known interface dependencies",
            ));
        }
        self.facts.insert(
            id,
            PlanFact {
                statement,
                interfaces,
                stale_at: None,
            },
        );
        Ok(())
    }

    pub fn fact(&self, id: &str) -> Option<String> {
        self.facts.get(id).map(|fact| match fact.stale_at {
            Some(revision) => format!("[STALE] plan {}: {}", revision.0, fact.statement),
            None => fact.statement.clone(),
        })
    }
}
