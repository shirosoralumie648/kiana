//! PMP change requests retain their origin, approval path, and superseded revision.

use serde::{Deserialize, Serialize};

use crate::fleet::{AgentId, CancelPolicy};
use crate::work_d0::intent::{IntentChange, IntentEdit};
use crate::work_d0::types::ConfirmationRef;

use super::budget::validate_amount;
use super::project::{ProjectState, blocked, invalid, validate_interface};
use super::{
    FrozenInterface, FrozenPlan, PlanRevision, WorkActor, WorkPhase, WorkProject, WorkProjectError,
};

/// Requested change to a frozen interface, goal, or Work budget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ChangeProposal {
    FrozenInterface {
        id: String,
        replacement: FrozenInterface,
    },
    Goal {
        edit: IntentEdit,
    },
    Budget {
        limit_usd: f64,
    },
}

/// Proposed change and evidence submitted for governance review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRequest {
    pub id: String,
    pub plan_revision: PlanRevision,
    pub rationale: String,
    pub evidence_refs: Vec<String>,
    pub proposal: ChangeProposal,
}

/// Source of a proposed change to governed Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeOrigin {
    MasterPm,
    Worker(#[serde(with = "crate::fleet::uuid_wire")] AgentId),
}

/// Decision state of a governed Work change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeStatus {
    PendingMaster,
    PendingUser,
    Approved { revision: PlanRevision },
    Rejected,
    Superseded,
}

impl ChangeStatus {
    fn pending(&self) -> bool {
        matches!(self, Self::PendingMaster | Self::PendingUser)
    }
}

/// Persisted request and decision history for a proposed Work change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub request: ChangeRequest,
    pub origin: ChangeOrigin,
    pub status: ChangeStatus,
    pub user_confirmation: Option<ConfirmationRef>,
}

/// The host binds this actor to the authenticated PM or an explicit user confirmation.
pub enum ChangeApproval {
    MasterPm,
    User(ConfirmationRef),
}

impl WorkProject {
    /// Records a proposal against the current plan revision.
    pub fn request_change(
        &self,
        actor: WorkActor,
        request: ChangeRequest,
    ) -> Result<ChangeRecord, WorkProjectError> {
        let WorkActor::MasterPm = actor;
        self.register_change(ChangeOrigin::MasterPm, request)
    }

    pub(super) fn request_worker_change(
        &self,
        agent: AgentId,
        request: ChangeRequest,
    ) -> Result<(), WorkProjectError> {
        self.register_change(ChangeOrigin::Worker(agent), request)
            .map(|_| ())
    }

    fn register_change(
        &self,
        origin: ChangeOrigin,
        request: ChangeRequest,
    ) -> Result<ChangeRecord, WorkProjectError> {
        let mut state = self.0.state.borrow_mut();
        if let Some(existing) = state.changes.get(&request.id)
            && existing.origin == origin
            && existing.request == request
        {
            return Ok(existing.clone());
        }
        let plan = state
            .plan
            .as_ref()
            .ok_or_else(|| blocked("a plan must be frozen first"))?;
        if !matches!(
            state.phase,
            WorkPhase::Planned | WorkPhase::Executing | WorkPhase::ChangeControl
        ) {
            return Err(blocked(
                "change request must reference the current execution plan",
            ));
        }
        request.validate(plan, state.changes.contains_key(&request.id))?;
        let mut draft = state.clone();
        draft.budget.refresh(&self.0.fleet)?;
        let active = draft.budget.active_ids();
        let record = ChangeRecord {
            request,
            origin,
            status: ChangeStatus::PendingMaster,
            user_confirmation: None,
        };
        draft
            .changes
            .insert(record.request.id.clone(), record.clone());
        draft.phase = WorkPhase::ChangeControl;
        self.persist(&draft)?;
        *state = draft;
        drop(state);
        for agent in active {
            self.0.fleet.request_cancel(agent, CancelPolicy::Retain)?;
        }
        Ok(record)
    }

    /// Lists requests still awaiting a decision.
    pub fn pending_changes(&self) -> Vec<ChangeRecord> {
        self.0
            .state
            .borrow()
            .changes
            .values()
            .filter(|change| change.status.pending())
            .cloned()
            .collect()
    }

    /// Approves a pending proposal with the required authority and updates the plan.
    pub fn approve_change(
        &self,
        id: &str,
        approval: ChangeApproval,
    ) -> Result<ChangeRecord, WorkProjectError> {
        let mut state = self.0.state.borrow_mut();
        let mut draft = state.clone();
        let (mut record, confirmation) = review(&draft, id, approval)?;
        if record.status == ChangeStatus::PendingMaster
            && !matches!(
                record.request.proposal,
                ChangeProposal::FrozenInterface { .. }
            )
        {
            record.status = ChangeStatus::PendingUser;
        } else {
            self.drain_required(&mut draft)?;
            let revision =
                self.apply_proposal(&mut draft, &record.request, confirmation.as_ref())?;
            for pending in draft
                .changes
                .values_mut()
                .filter(|change| change.status.pending())
            {
                pending.status = ChangeStatus::Superseded;
            }
            record.status = ChangeStatus::Approved { revision };
            record.user_confirmation = confirmation;
        }
        draft.changes.insert(id.to_owned(), record.clone());
        finish_change_control(&mut draft);
        self.persist(&draft)?;
        *state = draft;
        Ok(record)
    }

    /// Records the rejection of a pending proposal.
    pub fn reject_change(
        &self,
        id: &str,
        approval: ChangeApproval,
    ) -> Result<(), WorkProjectError> {
        let mut state = self.0.state.borrow_mut();
        let mut draft = state.clone();
        let (mut record, confirmation) = review(&draft, id, approval)?;
        record.status = ChangeStatus::Rejected;
        record.user_confirmation = confirmation;
        draft.changes.insert(id.to_owned(), record);
        if draft
            .changes
            .values()
            .all(|change| !change.status.pending())
        {
            self.drain_required(&mut draft)?;
        }
        finish_change_control(&mut draft);
        self.persist(&draft)?;
        *state = draft;
        Ok(())
    }

    fn drain_required(&self, draft: &mut ProjectState) -> Result<(), WorkProjectError> {
        draft.budget.refresh(&self.0.fleet)?;
        let active = draft.budget.active_ids();
        if active.is_empty() && self.0.pending_dispatches.get() == 0 {
            return Ok(());
        }
        for agent in active {
            self.0.fleet.request_cancel(agent, CancelPolicy::Retain)?;
        }
        Err(blocked("wait for the affected execution to drain"))
    }

    fn apply_proposal(
        &self,
        draft: &mut ProjectState,
        request: &ChangeRequest,
        confirmation: Option<&ConfirmationRef>,
    ) -> Result<PlanRevision, WorkProjectError> {
        let plan = draft.plan.as_mut().ok_or_else(|| blocked("plan missing"))?;
        request.validate(plan, false)?;
        let revision = plan
            .revision
            .next()
            .ok_or_else(|| blocked("plan revision overflow"))?;
        match &request.proposal {
            ChangeProposal::FrozenInterface { id, replacement } => {
                plan.interfaces.insert(id.clone(), replacement.clone());
            }
            ChangeProposal::Goal { edit } => {
                let confirmation = confirmation
                    .cloned()
                    .ok_or_else(|| blocked("user confirmation required"))?;
                draft
                    .goal
                    .apply_change(IntentChange {
                        expected: draft.goal.revision(),
                        confirmation,
                        edit: edit.clone(),
                    })
                    .map_err(|error| invalid(error.to_string()))?;
            }
            ChangeProposal::Budget { limit_usd } => draft
                .budget
                .update_limit(*limit_usd, self.0.authority.rules.max_budget_usd)?,
        }
        plan.revision = revision;
        Ok(revision)
    }
}

fn review(
    state: &ProjectState,
    id: &str,
    approval: ChangeApproval,
) -> Result<(ChangeRecord, Option<ConfirmationRef>), WorkProjectError> {
    let record = state
        .changes
        .get(id)
        .cloned()
        .ok_or_else(|| invalid("unknown change request"))?;
    let confirmation = match (&record.status, approval) {
        (ChangeStatus::PendingMaster, ChangeApproval::MasterPm) => None,
        (ChangeStatus::PendingUser, ChangeApproval::User(confirmation)) => {
            if confirmation.as_str().trim().is_empty()
                || state
                    .changes
                    .values()
                    .any(|change| change.user_confirmation.as_ref() == Some(&confirmation))
            {
                return Err(invalid("change review requires a fresh user confirmation"));
            }
            Some(confirmation)
        }
        _ => return Err(blocked("change review must follow its escalation path")),
    };
    Ok((record, confirmation))
}

fn finish_change_control(state: &mut ProjectState) {
    if state
        .changes
        .values()
        .all(|change| !change.status.pending())
    {
        state.phase = if state.agent_charters.is_empty() {
            WorkPhase::Planned
        } else {
            WorkPhase::Executing
        };
    }
}

impl ChangeRequest {
    /// Check that the proposal describes a change to an existing frozen plan.
    pub fn validate(
        &self,
        plan: &FrozenPlan,
        already_exists: bool,
    ) -> Result<(), WorkProjectError> {
        if plan.revision != self.plan_revision {
            return Err(blocked(
                "change request must reference the current execution plan",
            ));
        }
        if self.id.trim().is_empty()
            || self.rationale.trim().is_empty()
            || self.evidence_refs.is_empty()
            || self
                .evidence_refs
                .iter()
                .any(|reference| reference.trim().is_empty())
            || already_exists
        {
            return Err(invalid(
                "change request requires a unique ID, rationale and evidence",
            ));
        }
        match &self.proposal {
            ChangeProposal::FrozenInterface { id, replacement } => {
                validate_interface(id, replacement)?;
                if !plan.interfaces.contains_key(id) {
                    return Err(invalid(
                        "change request must refer to an existing frozen interface",
                    ));
                }
            }
            ChangeProposal::Budget { limit_usd } => validate_amount(*limit_usd)?,
            ChangeProposal::Goal { .. } => {}
        }
        Ok(())
    }
}
