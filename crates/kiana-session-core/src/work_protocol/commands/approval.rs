//! Approval decisions, standing grants, and recovery proposals on the Work control plane.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::work_protocol::WireState;
use crate::work_protocol::errors::{ErrorCode, ProtocolError};

wire_enum!("Current lifecycle state of an approval request.", ApprovalState {
    Pending => "Pending",
    ApprovedPendingExecution => "ApprovedPendingExecution",
    Executing => "Executing",
    Executed => "Executed",
    Failed => "Failed",
    Denied => "Denied",
    Expired => "Expired",
    Invalidated => "Invalidated",
    OutcomeUnknown => "OutcomeUnknown",
});

wire_enum!("Choices a client may record against a pending approval.", ApprovalDecision {
    AllowOnce => "allow_once",
    AllowAlways => "allow_always",
    Deny => "deny",
});

wire_enum!("Policy risk levels displayed with an approval prompt.", RiskLevel {
    Low => "low",
    Medium => "medium",
    High => "high",
    Critical => "critical",
});
wire_enum!("Expected degree to which an approved effect can be undone.", Reversibility {
    ReadOnly => "ReadOnly",
    Reversible => "Reversible",
    Irreversible => "Irreversible",
    Unknown => "Unknown",
});

/// Request identity and policy checks used to bind an approval decision to the operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalBinding {
    pub approval_id: String,
    pub work_uid: String,
    pub run_id: String,
    pub tool_call_id: String,
    pub attempt: u32,
    pub owner_epoch: u64,
    pub tool_fingerprint: String,
    pub args_digest: String,
    pub resource_scope_digest: String,
    pub policy_hash: String,
    pub policy_seq: u64,
    #[serde(deserialize_with = "crate::work_protocol::required_option")]
    pub grant_id: Option<String>,
    pub principal_id: String,
    pub agent_chain: Vec<String>,
    pub binding_version: u32,
    pub request_digest: String,
}

/// Display metadata about the operation's requested use of a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretUse {
    pub purpose: String,
    pub scope: String,
}

/// Displayable operation details shown for a permission decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalPayload {
    pub size: u64,
    pub truncated: bool,
    pub full_ref: Option<String>,
    pub pages: u32,
}

/// Scope preview for the standing permission offered in an approval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantPreview {
    pub resource_scope: Vec<String>,
    pub expires_at_ms: u64,
}

/// Persisted permission for a bounded scope and lifetime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingGrant {
    pub grant_id: String,
    pub principal_id: String,
    pub scope: GrantPreview,
}

wire_enum!("Recovery action categories referenced by a proposed approval.", RecoveryAction {
    Resume => "Resume",
    RetryStep => "RetryStep",
    MarkExecuted => "MarkExecuted",
    MarkNotExecutedAndRetry => "MarkNotExecutedAndRetry",
    Abandon => "Abandon",
    RestoreWorkspace => "RestoreWorkspace",
    ReviewLateResult => "ReviewLateResult",
    Defer => "Defer",
    Escalate => "Escalate",
});

/// Approval payload for an operation proposed by Work recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryProposal {
    pub action: RecoveryAction,
    pub reversibility: Reversibility,
    pub scope: Vec<String>,
    pub confirmations: u32,
    pub message_key: String,
    pub message_args: Vec<String>,
}

/// Permission request with its evidence, decision options, and time limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub binding: ApprovalBinding,
    pub status: WireState<ApprovalState>,
    pub decision_seq: u64,
    pub deadline_at_ms: u64,
    pub risk: WireState<RiskLevel>,
    pub message_key: String,
    pub message_args: Vec<String>,
    pub reversibility: WireState<Reversibility>,
    pub affected_resources: Vec<String>,
    pub payload: ApprovalPayload,
    pub secret_uses: Vec<SecretUse>,
    pub grant_preview: Option<GrantPreview>,
    pub actions: Vec<ApprovalDecision>,
    pub legacy_user_rule: Option<String>,
    pub recovery: Vec<RecoveryProposal>,
}

/// Client decision against a specific approval request and expected state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecide {
    pub approval_id: String,
    pub decision_seq: u64,
    pub decision: ApprovalDecision,
    pub scope: Option<GrantPreview>,
    pub reason: Option<String>,
    pub idempotency_key: Option<String>,
}

/// Applied outcome of an approval decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecided {
    pub approval_id: String,
    pub decision: ApprovalDecision,
    pub decision_seq: u64,
    pub decided_by: String,
    pub decided_at_ms: u64,
}

/// Expected state used to guard an approval against stale decisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalCas {
    pub approval_id: String,
    pub status: ApprovalState,
    pub decision_seq: u64,
}

/// One decision and its expected binding within a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalBatchItem {
    pub approval_id: String,
    pub decision_seq: u64,
}

/// Batch of independently guarded approval decisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDecideBatch {
    pub items: Vec<ApprovalBatchItem>,
    pub reason: String,
    pub idempotency_key: Option<String>,
}

/// Result recorded for an individual decision in a batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalBatchOutcome {
    pub approval_id: String,
    pub result: Option<ApprovalCas>,
    pub error: Option<ProtocolError>,
}

/// Request to revoke a previously issued standing grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRevokeGrant {
    pub grant_id: String,
    pub idempotency_key: Option<String>,
}

/// Acknowledgment of a standing grant revocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantRevoked {
    pub effective_at_ms: u64,
}

/// Fact identifying the standing grant revoked by an approval command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalGrantRevoked {
    pub grant_id: String,
    pub effective_at_ms: u64,
}

/// Tracks pending approval state, expiration, and single decision application.
#[derive(Debug)]
pub struct ApprovalGate {
    current: ApprovalCas,
    deadline_at_ms: u64,
    decision: Option<ApprovalDecision>,
}

impl ApprovalGate {
    /// Creates a pending approval gate for the given request and deadline.
    pub fn new(approval_id: String, deadline_at_ms: u64) -> Self {
        Self {
            current: ApprovalCas {
                approval_id,
                status: ApprovalState::Pending,
                decision_seq: 0,
            },
            deadline_at_ms,
            decision: None,
        }
    }

    /// Updates a pending approval once its deadline has passed.
    pub fn expire(&mut self, now_ms: u64) {
        if self.current.status == ApprovalState::Pending && now_ms >= self.deadline_at_ms {
            self.current.status = ApprovalState::Expired;
        }
    }

    /// Applies a decision if the approval is still pending and bound to this request.
    pub fn decide(
        &mut self,
        request: &ApprovalDecide,
        now_ms: u64,
    ) -> Result<ApprovalCas, ProtocolError> {
        if request.approval_id != self.current.approval_id {
            return Err(ProtocolError::new(ErrorCode::NotFound));
        }
        self.expire(now_ms);
        if request.decision_seq.checked_add(1) == Some(self.current.decision_seq)
            && self.decision == Some(request.decision)
        {
            return Ok(self.current.clone());
        }
        if self.current.status != ApprovalState::Pending
            || request.decision_seq != self.current.decision_seq
        {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current": {"status": self.current.status, "decision_seq": self.current.decision_seq}}),
            ));
        }
        self.current.decision_seq += 1;
        self.current.status = match request.decision {
            ApprovalDecision::Deny => ApprovalState::Denied,
            _ => ApprovalState::ApprovedPendingExecution,
        };
        self.decision = Some(request.decision);
        Ok(self.current.clone())
    }
}
