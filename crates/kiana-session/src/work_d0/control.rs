//! Durable state owned by the Work command reducer and shared by both ledger formats.

mod acceptance_proof;
pub mod management;
pub(crate) mod manual_acceptance;
mod payload;
mod plan;
pub mod protection;
pub use plan::{GraphStep, PlanVersion};

pub use acceptance_proof::WorkAcceptanceProof;
pub use manual_acceptance::{ManualAcceptanceAudit, ManualReviewContract};

use std::collections::BTreeMap;

use kiana_session_core::work_protocol::{
    commands::{AcceptanceKey, WorkCommand, WorkCommandRequest},
    partitions::{MemoryCandidate, MemoryCandidateState},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use payload::{confirm, deadline, optional_text, reconcile, refs, text};

use super::{CommitError, ledger::WorkLifecycleV3};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkControl {
    pub objective: Option<String>,
    pub intent_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_contract: Option<super::intent::GoalContract>,
    /// Confirmed file restrictions are bound to this contract, never inferred from prose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protection: Option<protection::Protection>,
    pub graph_revision: u64,
    /// Missing in older single-goal plans. An explicit empty graph is valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<GraphStep>>,
    // v2 stores a replace-in-place header. v3 has its own journal snapshots.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub plan_versions: BTreeMap<u64, PlanVersion>,
    pub plan: PlanDisposition,
    pub paused: bool,
    pub cancel_run: Option<String>,
    pub steering: Option<String>,
    pub deadline_at_ms: Option<u64>,
    pub visibility: WorkVisibility,
    pub budget: WorkBudget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub management: Option<management::Management>,
    pub context: WorkContext,
    pub facts: BTreeMap<String, CorrectedFact>,
    pub candidates: BTreeMap<String, MemoryCandidate>,
    pub review: WorkReview,
    pub acceptance: WorkAcceptance,
    pub last_change: Option<WorkControlChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_acceptance_audit: Option<ManualAcceptanceAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_review_contract: Option<ManualReviewContract>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanDisposition {
    #[default]
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkVisibility {
    #[default]
    Private,
    Tenant,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkBudget {
    pub permanent_micro_usd: Option<u64>,
    pub temporary_micro_usd: u64,
    pub waiting: bool,
    pub accepted_partial: bool,
}

impl WorkBudget {
    pub fn limit(&self) -> Option<u64> {
        let limit = self.permanent_micro_usd.unwrap_or_default() + self.temporary_micro_usd;
        (self.permanent_micro_usd.is_some() || limit > 0).then_some(limit)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkContext {
    pub revision: u64,
    pub expanded_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrectedFact {
    pub version: u64,
    pub correction: String,
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDisposition {
    #[default]
    Pending,
    Continued,
    EvidenceRequested,
    ChangeRequested,
    ReplanRequested,
    Revoked,
    Reassigned,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkReview {
    pub disposition: ReviewDisposition,
    pub reason: Option<String>,
    pub assignee: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkAcceptance {
    pub key: Option<AcceptanceKey>,
    pub evidence_refs: Vec<String>,
    pub override_reason: Option<String>,
    #[serde(default)]
    pub superseded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<WorkAcceptanceProof>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkControlChange {
    pub command: WorkCommand,
    pub payload: Value,
    pub actor: String,
    pub at_ms: u64,
    pub command_id: String,
    pub submission: Option<AcceptanceKey>,
}

impl WorkControlChange {
    pub fn from_request(
        request: &WorkCommandRequest,
        actor: &str,
        at_ms: u64,
        command_id: &str,
    ) -> Self {
        Self {
            command: request.command,
            payload: request.payload.clone(),
            actor: actor.into(),
            at_ms,
            command_id: command_id.into(),
            submission: None,
        }
    }
}

impl WorkControl {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub(crate) fn can_start_run(&self, at_ms: u64) -> bool {
        !self.paused
            && !self.budget.waiting
            && self.management.as_ref().is_none_or(|m| !m.exhausted())
            && self.plan != PlanDisposition::Rejected
            && (self.graph_revision == 0 || self.plan == PlanDisposition::Approved)
            && self.deadline_at_ms.is_none_or(|deadline| at_ms < deadline)
    }

    pub(crate) fn reset_run(&mut self) {
        self.cancel_run = None;
        self.steering = None;
        self.acceptance = WorkAcceptance::default();
    }

    pub(crate) fn finish_run(&mut self) {
        self.budget.temporary_micro_usd = 0;
    }

    pub(crate) fn propose_memory_candidate(
        &mut self,
        candidate: MemoryCandidate,
    ) -> Result<(), CommitError> {
        if candidate.state != MemoryCandidateState::Proposed.into()
            || candidate.candidate_id.trim().is_empty()
            || candidate.source_refs.is_empty()
            || candidate.summary_ref.trim().is_empty()
        {
            return Err(invalid("invalid Work memory candidate"));
        }
        if self.candidates.contains_key(&candidate.candidate_id) {
            return Err(conflict("memory candidate already exists"));
        }
        self.candidates
            .insert(candidate.candidate_id.clone(), candidate);
        Ok(())
    }

    pub(crate) fn apply(
        &mut self,
        lifecycle: &mut WorkLifecycleV3,
        active_run: Option<&str>,
        change: &WorkControlChange,
    ) -> Result<(), CommitError> {
        let payload = &change.payload;
        if !payload.is_object() && !payload.is_null() {
            return Err(invalid("payload must be an object"));
        }
        if *lifecycle == WorkLifecycleV3::Archived {
            return Err(conflict("Work is archived"));
        }

        use WorkCommand::*;
        match change.command {
            PlanApprove | PlanReject | PlanForceAccept | PlanChangeGoal | RunPause | RunResume
            | RunCancel | RunSteer => {
                self.apply_plan_and_run(lifecycle, active_run, change)?;
            }
            AcceptanceSubmit
            | AcceptanceProve
            | AcceptanceReplan
            | AcceptanceCloseOrReconcile
            | AcceptanceAcceptUnverified => {
                self.apply_acceptance(lifecycle, active_run, change)?;
            }
            BudgetTopupTemporary
            | BudgetTopupPermanent
            | BudgetAcceptPartial
            | BudgetWait
            | ContextExpand
            | ContextRecompile
            | FactCorrect
            | WorkArchive
            | WorkDeadlineSet
            | WorkVisibilityChange
            | MemoryCandidatePromote
            | MemoryCandidateDiscard => {
                self.apply_work_settings(lifecycle, active_run, change)?;
            }
            ReviewContinue
            | ReviewRequestEvidence
            | ReviewRequestChange
            | ReviewReplan
            | ReviewRevoke
            | ReviewReassign => self.apply_review(active_run, change)?,
        }
        if matches!(
            change.command,
            PlanChangeGoal | AcceptanceReplan | ReviewReplan
        ) && let Some(steps) = change.payload.get("steps")
        {
            self.steps = Some(plan::validated(steps)?);
        }
        self.last_change = Some(change.clone());
        Ok(())
    }

    fn apply_plan_and_run(
        &mut self,
        lifecycle: &mut WorkLifecycleV3,
        active_run: Option<&str>,
        change: &WorkControlChange,
    ) -> Result<(), CommitError> {
        use WorkCommand::*;
        use WorkLifecycleV3::*;
        let payload = &change.payload;
        match change.command {
            PlanApprove | PlanReject | PlanForceAccept => {
                require(active_run.is_none(), "an active Run owns the plan")?;
                if change.command == PlanForceAccept {
                    confirm(payload)?;
                    if payload["max_revisions"].as_u64() != Some(8) {
                        return Err(invalid("max_revisions must be 8"));
                    }
                }
                self.plan = if change.command == PlanReject {
                    PlanDisposition::Rejected
                } else {
                    PlanDisposition::Approved
                };
            }
            PlanChangeGoal => {
                confirm(payload)?;
                require(active_run.is_none(), "an active Run owns the goal")?;
                self.objective = Some(text(payload, "objective")?);
                self.intent_revision = next(self.intent_revision)?;
                self.replan()?;
            }
            RunPause | RunResume => {
                require(
                    !matches!(lifecycle, Closed | Accepted | UserAcceptedUnverified),
                    "Work cannot be scheduled",
                )?;
                self.paused = change.command == RunPause;
            }
            RunCancel => {
                let run = active_run.ok_or_else(|| conflict("Work has no active Run"))?;
                self.cancel_run = Some(run.to_owned());
            }
            RunSteer => {
                require(active_run.is_some(), "Work has no active Run")?;
                self.steering = Some(text(payload, "text")?);
            }
            _ => unreachable!("command routed by apply"),
        }
        Ok(())
    }

    fn apply_acceptance(
        &mut self,
        lifecycle: &mut WorkLifecycleV3,
        active_run: Option<&str>,
        change: &WorkControlChange,
    ) -> Result<(), CommitError> {
        use WorkCommand::*;
        use WorkLifecycleV3::*;
        let payload = &change.payload;
        match change.command {
            AcceptanceSubmit => {
                require(
                    matches!(lifecycle, Open | Rejected | Submitted),
                    "Work cannot be submitted",
                )?;
                if let Some(key) = &change.submission {
                    self.acceptance = WorkAcceptance {
                        key: Some(key.clone()),
                        ..WorkAcceptance::default()
                    };
                }
                *lifecycle = Submitted;
            }
            AcceptanceProve => {
                require(*lifecycle == Submitted, "Work is not submitted")?;
                let refs = refs(payload, "evidence_refs")?;
                if refs.is_empty() {
                    return Err(invalid("proof requires evidence_refs"));
                }
                for id in refs {
                    if !self.acceptance.evidence_refs.contains(&id) {
                        self.acceptance.evidence_refs.push(id);
                    }
                }
            }
            AcceptanceReplan => {
                require(active_run.is_none(), "an active Run owns the plan")?;
                require(
                    matches!(lifecycle, Submitted | Rejected),
                    "Work is not submitted or rejected",
                )?;
                self.request_replan(payload)?;
                self.acceptance = WorkAcceptance {
                    superseded: true,
                    ..WorkAcceptance::default()
                };
                *lifecycle = Open;
            }
            AcceptanceCloseOrReconcile => {
                confirm(payload)?;
                require(active_run.is_none(), "Work has an active Run")?;
                require(
                    matches!(
                        lifecycle,
                        Submitted
                            | Rejected
                            | Accepted
                            | UserAcceptedUnverified
                            | NeedsManualReconciliation
                    ),
                    "Work cannot be closed from this state",
                )?;
                if *lifecycle == NeedsManualReconciliation {
                    *lifecycle = reconcile(payload)?;
                } else {
                    *lifecycle = Closed;
                }
            }
            AcceptanceAcceptUnverified => self.apply_manual_acceptance(lifecycle, change)?,
            _ => unreachable!("command routed by apply"),
        }
        Ok(())
    }

    fn apply_work_settings(
        &mut self,
        lifecycle: &mut WorkLifecycleV3,
        active_run: Option<&str>,
        change: &WorkControlChange,
    ) -> Result<(), CommitError> {
        use WorkCommand::*;
        use WorkLifecycleV3::*;
        let payload = &change.payload;
        match change.command {
            BudgetTopupTemporary | BudgetTopupPermanent => self.top_up(change.command, payload)?,
            BudgetAcceptPartial => {
                confirm(payload)?;
                require(active_run.is_none(), "Work has an active Run")?;
                require(
                    matches!(lifecycle, Open | Submitted | Rejected),
                    "Work is already final",
                )?;
                self.budget.accepted_partial = true;
                self.budget.waiting = false;
                *lifecycle = Submitted;
            }
            BudgetWait => self.budget.waiting = true,
            ContextExpand => {
                let expanded = refs(payload, "context_refs")?;
                if expanded.is_empty() {
                    return Err(invalid("expansion requires context_refs"));
                }
                for id in expanded {
                    if !self.context.expanded_refs.contains(&id) {
                        self.context.expanded_refs.push(id);
                    }
                }
                self.context.revision = next(self.context.revision)?;
            }
            ContextRecompile => self.context.revision = next(self.context.revision)?,
            FactCorrect => {
                let id = text(payload, "fact_id")?;
                let actual = self.facts.get(&id).map_or(0, |fact| fact.version);
                if let Some(expected) = payload["expected_version"].as_u64() {
                    require(expected == actual, "fact version changed")?;
                }
                self.facts.insert(
                    id,
                    CorrectedFact {
                        version: next(actual)?,
                        correction: text(payload, "patch")
                            .or_else(|_| text(payload, "correction"))?,
                        evidence_refs: refs(payload, "evidence_refs")?,
                    },
                );
            }
            WorkArchive => {
                require(active_run.is_none(), "Work has an active Run")?;
                if !matches!(lifecycle, Closed | Accepted | UserAcceptedUnverified) {
                    confirm(payload)?;
                }
                *lifecycle = Archived;
            }
            WorkDeadlineSet => self.deadline_at_ms = deadline(payload)?,
            WorkVisibilityChange => {
                self.visibility = match payload["visibility"].as_str() {
                    Some("private") => WorkVisibility::Private,
                    Some("tenant") => WorkVisibility::Tenant,
                    _ => return Err(invalid("visibility must be private or tenant")),
                };
            }
            MemoryCandidatePromote | MemoryCandidateDiscard => {
                let id = text(payload, "candidate_id")?;
                let promoted = change.command == MemoryCandidatePromote;
                if promoted {
                    confirm(payload)?;
                }
                let candidate = self
                    .candidates
                    .get_mut(&id)
                    .ok_or_else(|| invalid("unknown memory candidate"))?;
                require(
                    candidate.state == MemoryCandidateState::Proposed.into(),
                    "memory candidate has already been decided",
                )?;
                candidate.state = if promoted {
                    MemoryCandidateState::Promoted
                } else {
                    MemoryCandidateState::Discarded
                }
                .into();
            }
            _ => unreachable!("command routed by apply"),
        }
        Ok(())
    }

    fn apply_review(
        &mut self,
        active_run: Option<&str>,
        change: &WorkControlChange,
    ) -> Result<(), CommitError> {
        use WorkCommand::*;
        let payload = &change.payload;
        match change.command {
            ReviewReplan => {
                require(active_run.is_none(), "an active Run owns the plan")?;
                self.request_replan(payload)?;
            }
            ReviewContinue
            | ReviewRequestEvidence
            | ReviewRequestChange
            | ReviewRevoke
            | ReviewReassign => {
                self.review.reason = optional_text(payload, "reason")?;
                self.review.disposition = match change.command {
                    ReviewContinue => ReviewDisposition::Continued,
                    ReviewRequestEvidence => ReviewDisposition::EvidenceRequested,
                    ReviewRequestChange => ReviewDisposition::ChangeRequested,
                    ReviewRevoke => {
                        self.review.assignee = None;
                        ReviewDisposition::Revoked
                    }
                    ReviewReassign => {
                        self.review.assignee = Some(text(payload, "assignee")?);
                        ReviewDisposition::Reassigned
                    }
                    _ => unreachable!(),
                };
            }
            _ => unreachable!("command routed by apply"),
        }
        Ok(())
    }

    fn request_replan(&mut self, payload: &Value) -> Result<(), CommitError> {
        self.replan()?;
        self.review.disposition = ReviewDisposition::ReplanRequested;
        self.review.reason =
            optional_text(payload, "plan_revision_reason")?.or(optional_text(payload, "reason")?);
        Ok(())
    }

    fn replan(&mut self) -> Result<(), CommitError> {
        self.graph_revision = next(self.graph_revision)?;
        self.plan = PlanDisposition::Pending;
        Ok(())
    }

    fn top_up(&mut self, command: WorkCommand, payload: &Value) -> Result<(), CommitError> {
        let amount = payload["amount_micro_usd"]
            .as_u64()
            .filter(|amount| *amount > 0)
            .ok_or_else(|| invalid("top-up requires a positive amount_micro_usd"))?;
        self.budget
            .limit()
            .unwrap_or_default()
            .checked_add(amount)
            .filter(|amount| *amount <= super::ledger::MAX_SAFE_JSON_INTEGER)
            .ok_or_else(|| invalid("budget limit overflow"))?;
        if command == WorkCommand::BudgetTopupTemporary {
            self.budget.temporary_micro_usd += amount;
        } else {
            self.budget.permanent_micro_usd =
                Some(self.budget.permanent_micro_usd.unwrap_or_default() + amount);
        }
        self.budget.waiting = false;
        Ok(())
    }
}

fn next(value: u64) -> Result<u64, CommitError> {
    value
        .checked_add(1)
        .filter(|value| *value <= super::ledger::MAX_SAFE_JSON_INTEGER)
        .ok_or_else(|| conflict("revision exhausted"))
}

fn require(condition: bool, reason: &str) -> Result<(), CommitError> {
    if condition {
        Ok(())
    } else {
        Err(conflict(reason))
    }
}

fn invalid(message: impl Into<String>) -> CommitError {
    CommitError::InvalidChange(message.into())
}

fn conflict(reason: &str) -> CommitError {
    CommitError::InvalidTransition(reason.into())
}
