//! Binds proposed recovery actions to facts for approval and later execution.

use serde::{Deserialize, Serialize};

use super::checkpoint::sha256_hex;
use super::{EvidenceLocator, RecoveryMode, ResumeDrift, json_string};

/// Operation that can be proposed for explicit recovery approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryProposalAction {
    Resume,
    RetryStep,
    MarkExecuted,
    MarkNotExecutedAndRetry,
    Abandon,
    RestoreWorkspace,
    ReviewLateResult,
    Defer,
    Escalate,
}

/// Lifecycle state of a pending or resolved recovery proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    Pending,
    Applied,
    Rejected,
    Superseded,
    Escalated,
    Expired,
}

/// Current Work and evidence identity that a proposal decision must match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalBinding {
    pub work_uid: String,
    pub run_id: String,
    pub run_seq: u64,
    pub terminal_seq: Option<u64>,
    pub epoch: u64,
    pub plan_hash: String,
}

/// Reason a recovered operation needs an explicit decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
pub enum ProposalReason {
    SourceConflict,
    RunTerminal,
    ApprovalBindingMismatch,
    ResumeBindingDrift { fields: Vec<ResumeDrift> },
    OutcomeUnknown,
    WorkspaceRestore,
    LateEvidence,
    DeadLetter,
}

/// Time-bounded proposed action tied to the evidence available when it was created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryProposal {
    pub proposal_id: String,
    pub mode: RecoveryMode,
    pub action: RecoveryProposalAction,
    pub binding: ProposalBinding,
    pub reason: ProposalReason,
    pub evidence: Vec<EvidenceLocator>,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub state: ProposalState,
}

impl RecoveryProposal {
    pub(super) fn new(
        binding: ProposalBinding,
        mode: RecoveryMode,
        action: RecoveryProposalAction,
        reason: ProposalReason,
        evidence: Vec<EvidenceLocator>,
        now_ms: u64,
    ) -> Self {
        // Decimal strings keep the internal identity exact for the full u64 range.
        let identity = json_string(&(
            &binding.work_uid,
            &binding.run_id,
            binding.run_seq.to_string(),
            binding.terminal_seq.map(|seq| seq.to_string()),
            binding.epoch.to_string(),
            &binding.plan_hash,
            mode,
            action,
            &reason,
            &evidence,
        ));
        Self {
            proposal_id: sha256_hex(identity.as_bytes()),
            mode,
            action,
            binding,
            reason,
            evidence,
            created_at_ms: now_ms,
            expires_at_ms: None,
            state: ProposalState::Pending,
        }
    }

    /// Updates proposal state against current bindings and expiration time.
    pub fn refresh(&mut self, current: &ProposalBinding, now_ms: u64) -> ProposalState {
        if self.state == ProposalState::Pending {
            if self.binding != *current {
                self.state = ProposalState::Superseded;
            } else if self.expires_at_ms.is_some_and(|expires| now_ms >= expires) {
                self.state = ProposalState::Expired;
            }
        }
        self.state
    }

    /// Returns the new state once. Only a transition to Applied authorizes applying the action.
    pub fn decide(
        &mut self,
        current: &ProposalBinding,
        decision: &RecoveryDecision,
        now_ms: u64,
    ) -> Option<ProposalState> {
        let before = self.state;
        self.refresh(current, now_ms);
        if self.state == ProposalState::Pending
            && decision.proposal_id == self.proposal_id
            && decision.expected_plan_hash == self.binding.plan_hash
            && matches!(
                decision.decided_by,
                Decider::User | Decider::AuthorizedHostPolicy
            )
        {
            self.state = match decision.decision {
                ProposalDecision::Apply => ProposalState::Applied,
                ProposalDecision::Reject => ProposalState::Rejected,
                ProposalDecision::Escalate => ProposalState::Escalated,
            };
        }
        (before != self.state).then_some(self.state)
    }

    /// Serializes this recovery proposal for storage or reporting.
    pub fn to_json_string(&self) -> String {
        json_string(self)
    }
}

/// Decision recorded about a proposed recovery operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalDecision {
    Apply,
    Reject,
    Escalate,
}

/// Identity of the principal that made a recovery decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decider {
    User,
    /// The host validated a prior grant covering this action.
    AuthorizedHostPolicy,
    System,
}

/// Decision and binding recorded for a recovery proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryDecision {
    pub proposal_id: String,
    pub expected_plan_hash: String,
    pub decision: ProposalDecision,
    pub decided_by: Decider,
}

/// Explicit resolution selected when automatic recovery encounters conflicting evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationResolution {
    MarkExecuted,
    MarkNotExecutedAndRetry,
    Abandon,
}
