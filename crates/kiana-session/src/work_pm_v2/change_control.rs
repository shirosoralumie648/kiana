//! PMP change requests retain their origin, approval path, and superseded revision.

use serde::{Deserialize, Serialize};

use crate::fleet::{AgentId, CancelPolicy};
use crate::work_d0::intent::IntentEdit;

use super::budget::validate_amount;
use super::project::{blocked, invalid, validate_interface};
use super::{FrozenInterface, FrozenPlan, PlanRevision, WorkPhase, WorkProject, WorkProjectError};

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRequest {
    pub id: String,
    pub plan_revision: PlanRevision,
    pub rationale: String,
    pub evidence_refs: Vec<String>,
    pub proposal: ChangeProposal,
}

pub(super) struct WorkerChange {
    request: ChangeRequest,
    agent: AgentId,
}

impl WorkProject {
    pub(super) fn request_worker_change(
        &self,
        agent: AgentId,
        request: ChangeRequest,
    ) -> Result<(), WorkProjectError> {
        let mut state = self.0.state.borrow_mut();
        if state
            .changes
            .get(&request.id)
            .is_some_and(|existing| existing.agent == agent && existing.request == request)
        {
            return Ok(());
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
        state.budget.refresh(&self.0.fleet)?;
        let active = state.budget.active_ids();
        state
            .changes
            .insert(request.id.clone(), WorkerChange { request, agent });
        state.phase = WorkPhase::ChangeControl;
        drop(state);
        // Drain the current work while retaining evidence for review.
        for agent in active {
            self.0.fleet.request_cancel(agent, CancelPolicy::Retain)?;
        }
        Ok(())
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
