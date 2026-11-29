use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::WireState;
use super::errors::{ErrorCode, ProtocolError};
use super::foreground::FocusSlot;

pub const FOCUS_TTL_MS: u64 = 600_000;
pub const FOCUS_RENEW_MS: u64 = 60_000;
pub const ATTENTION_TTL_MS: u64 = 60_000;
pub const ATTENTION_HEARTBEAT_MS: u64 = 20_000;
pub const IDEMPOTENCY_RETENTION_MS: u64 = 86_400_000;

wire_enum!(WorkCommand {
    PlanApprove => "plan.approve",
    PlanReject => "plan.reject",
    PlanChangeGoal => "plan.change_goal",
    PlanForceAccept => "plan.force_accept",
    RunPause => "run.pause",
    RunResume => "run.resume",
    RunCancel => "run.cancel",
    RunSteer => "run.steer",
    AcceptanceSubmit => "acceptance.submit",
    AcceptanceProve => "acceptance.prove",
    AcceptanceReplan => "acceptance.replan",
    AcceptanceCloseOrReconcile => "acceptance.close_or_reconcile",
    AcceptanceAcceptUnverified => "acceptance.accept_unverified",
    BudgetTopupTemporary => "budget.topup_temporary",
    BudgetTopupPermanent => "budget.topup_permanent",
    BudgetAcceptPartial => "budget.accept_partial",
    BudgetWait => "budget.wait",
    ContextExpand => "context.expand",
    ContextRecompile => "context.recompile",
    FactCorrect => "fact.correct",
    WorkArchive => "work.archive",
    WorkDeadlineSet => "work.deadline.set",
    WorkVisibilityChange => "work.visibility.change",
    MemoryCandidatePromote => "memory.candidate.promote",
    MemoryCandidateDiscard => "memory.candidate.discard",
    ReviewContinue => "review.continue",
    ReviewRequestEvidence => "review.request_evidence",
    ReviewRequestChange => "review.request_change",
    ReviewReplan => "review.replan",
    ReviewRevoke => "review.revoke",
    ReviewReassign => "review.reassign",
});

wire_enum!(WriteState {
    Held => "held",
    Committed => "committed",
    Failed => "failed",
    Unknown => "unknown",
});

impl WriteState {
    pub fn after_disconnect(self) -> Self {
        match self {
            Self::Held => Self::Unknown,
            state => state,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceKey {
    pub work_uid: String,
    pub run_id: String,
    pub submission_seq: u64,
    pub epoch: u64,
    pub criteria_version: u64,
    pub criteria_hash: String,
    pub base: String,
    pub head: String,
    pub artifact_digest: String,
    pub test_source_hash: String,
    pub env: String,
    pub runner_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verifier_id: Option<String>,
    pub policy_version: u64,
    pub hash_scheme: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkCommandRequest {
    pub work_uid: String,
    pub command: WorkCommand,
    pub expected_revision: Option<u64>,
    pub expected_owner_epoch: Option<u64>,
    pub expected_graph_rev: Option<u64>,
    pub graph_hash: Option<String>,
    pub acceptance_key: Option<AcceptanceKey>,
    pub expected_focus_epoch: Option<u64>,
    pub expected_repair_generation: Option<u64>,
    pub payload: Value,
    pub idempotency_key: String,
}

impl WorkCommandRequest {
    pub fn validate(&self) -> Result<(), ErrorCode> {
        if self.idempotency_key.is_empty()
            || self.work_uid.is_empty()
            || self.expected_graph_rev.is_some() != self.graph_hash.is_some()
            || (matches!(
                self.command,
                WorkCommand::RunSteer | WorkCommand::ContextExpand
            ) && self.expected_focus_epoch.is_none())
            || self
                .acceptance_key
                .as_ref()
                .is_some_and(|key| key.work_uid != self.work_uid)
        {
            return Err(ErrorCode::InvalidParams);
        }
        if matches!(
            self.command,
            WorkCommand::AcceptanceProve
                | WorkCommand::AcceptanceReplan
                | WorkCommand::AcceptanceCloseOrReconcile
                | WorkCommand::AcceptanceAcceptUnverified
        ) && self.acceptance_key.is_none()
        {
            return Err(ErrorCode::InvalidParams);
        }
        if self.command == WorkCommand::AcceptanceAcceptUnverified
            && self.payload["confirm"] != true
        {
            return Err(ErrorCode::InvalidParams);
        }
        Ok(())
    }

    pub fn check_repair_generation(&self, current_generation: u64) -> Result<(), ProtocolError> {
        if self.expected_repair_generation == Some(current_generation) {
            Ok(())
        } else {
            Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"reason": "repair_generation_mismatch", "current": {"generation": current_generation}}),
            ))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAccepted {
    pub command_id: String,
    pub state: WriteState,
    pub server_time_ms: u64,
    pub trace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptAttachment {
    pub attachment_ref: String,
    pub media_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPrompt {
    pub session_id: Option<String>,
    pub text: String,
    pub attachments: Vec<PromptAttachment>,
    pub expected_focus_epoch: u64,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptAccepted {
    pub turn_id: String,
    pub accepted_seq: u64,
    pub server_time_ms: u64,
    pub trace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInterrupt {
    pub session_id: String,
    pub idempotency_key: String,
}

wire_enum!(ApprovalState {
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

wire_enum!(ApprovalDecision {
    AllowOnce => "allow_once",
    AllowAlways => "allow_always",
    Deny => "deny",
});

wire_enum!(RiskLevel { Low => "low", Medium => "medium", High => "high", Critical => "critical" });
wire_enum!(Reversibility {
    ReadOnly => "ReadOnly",
    Reversible => "Reversible",
    Irreversible => "Irreversible",
    Unknown => "Unknown",
});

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
    #[serde(deserialize_with = "super::required_option")]
    pub grant_id: Option<String>,
    pub principal_id: String,
    pub agent_chain: Vec<String>,
    pub binding_version: u32,
    pub request_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretUse {
    pub purpose: String,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalPayload {
    pub size: u64,
    pub truncated: bool,
    pub full_ref: Option<String>,
    pub pages: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantPreview {
    pub resource_scope: Vec<String>,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingGrant {
    pub grant_id: String,
    pub principal_id: String,
    pub scope: GrantPreview,
}

wire_enum!(RecoveryAction {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryProposal {
    pub action: RecoveryAction,
    pub reversibility: Reversibility,
    pub scope: Vec<String>,
    pub confirmations: u32,
    pub message_key: String,
    pub message_args: Vec<String>,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecide {
    pub approval_id: String,
    pub decision_seq: u64,
    pub decision: ApprovalDecision,
    pub scope: Option<GrantPreview>,
    pub reason: Option<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecided {
    pub approval_id: String,
    pub decision: ApprovalDecision,
    pub decision_seq: u64,
    pub decided_by: String,
    pub decided_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalCas {
    pub approval_id: String,
    pub status: ApprovalState,
    pub decision_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalBatchItem {
    pub approval_id: String,
    pub decision_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDecideBatch {
    pub items: Vec<ApprovalBatchItem>,
    pub reason: String,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalBatchOutcome {
    pub approval_id: String,
    pub result: Option<ApprovalCas>,
    pub error: Option<ProtocolError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRevokeGrant {
    pub grant_id: String,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantRevoked {
    pub effective_at_ms: u64,
}

#[derive(Debug)]
pub struct ApprovalGate {
    current: ApprovalCas,
    deadline_at_ms: u64,
    decision: Option<ApprovalDecision>,
}

impl ApprovalGate {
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

    pub fn expire(&mut self, now_ms: u64) {
        if self.current.status == ApprovalState::Pending && now_ms >= self.deadline_at_ms {
            self.current.status = ApprovalState::Expired;
        }
    }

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusUse {
    pub work_uid: String,
    pub expected_focus_epoch: u64,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusRenew {
    pub expected_focus_epoch: u64,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusRelease {
    pub expected_focus_epoch: u64,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusReleased {
    pub released: bool,
    pub focus_epoch: u64,
}

#[derive(Debug, Default)]
pub struct FocusLease {
    epoch: u64,
    slot: Option<FocusSlot>,
}

impl FocusLease {
    pub fn apply(
        &mut self,
        client_id: &str,
        request: &FocusUse,
        is_root_work: bool,
        now_ms: u64,
    ) -> Result<FocusSlot, ProtocolError> {
        if request.work_uid.is_empty() || !is_root_work {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        self.expire(now_ms);
        if request.expected_focus_epoch != self.epoch
            || self
                .slot
                .as_ref()
                .is_some_and(|slot| slot.owner_client_id != client_id)
        {
            return Err(self.conflict());
        }
        self.epoch = self
            .epoch
            .checked_add(1)
            .ok_or_else(|| ProtocolError::new(ErrorCode::Capacity))?;
        let slot = FocusSlot {
            work_uid: request.work_uid.clone(),
            focus_epoch: self.epoch,
            owner_client_id: client_id.into(),
            lease_expires_at_ms: now_ms.saturating_add(FOCUS_TTL_MS),
        };
        self.slot = Some(slot.clone());
        Ok(slot)
    }

    pub fn renew(
        &mut self,
        client_id: &str,
        request: &FocusRenew,
        now_ms: u64,
    ) -> Result<FocusSlot, ProtocolError> {
        self.check(client_id, request.expected_focus_epoch, now_ms)?;
        let slot = self.slot.as_mut().expect("checked focus");
        slot.lease_expires_at_ms = now_ms.saturating_add(FOCUS_TTL_MS);
        Ok(slot.clone())
    }

    pub fn release(
        &mut self,
        client_id: &str,
        request: &FocusRelease,
        now_ms: u64,
    ) -> Result<FocusReleased, ProtocolError> {
        self.check(client_id, request.expected_focus_epoch, now_ms)?;
        self.slot = None;
        Ok(FocusReleased {
            released: true,
            focus_epoch: self.epoch,
        })
    }

    pub fn check(
        &mut self,
        client_id: &str,
        expected: u64,
        now_ms: u64,
    ) -> Result<(), ProtocolError> {
        self.expire(now_ms);
        if expected != self.epoch
            || self
                .slot
                .as_ref()
                .is_none_or(|slot| slot.owner_client_id != client_id)
        {
            return Err(self.conflict());
        }
        Ok(())
    }

    fn expire(&mut self, now_ms: u64) {
        if self
            .slot
            .as_ref()
            .is_some_and(|slot| now_ms >= slot.lease_expires_at_ms)
        {
            self.slot = None;
        }
    }

    fn conflict(&self) -> ProtocolError {
        ProtocolError::with_data(
            ErrorCode::Conflict,
            json!({"reason": "focus_epoch_mismatch", "current": {
                "work_uid": self.slot.as_ref().map(|slot| &slot.work_uid),
                "focus_epoch": self.epoch,
                "owner_client_id": self.slot.as_ref().map(|slot| &slot.owner_client_id),
            }}),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionClaim {
    pub request_id: String,
    pub claim_epoch: Option<u64>,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionClaimed {
    pub claim_epoch: u64,
    pub expires_at_ms: u64,
}

wire_enum!(AttentionOutcome {
    Answer => "answer",
    Later => "later",
    Delegate => "delegate",
    Proceed => "proceed",
    Decline => "decline",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionResponse {
    pub request_id: String,
    pub claim_epoch: u64,
    pub outcome: AttentionOutcome,
    pub answer: Option<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionTimeout {
    pub request_id: String,
    pub claim_epoch: Option<u64>,
    pub idempotency_key: Option<String>,
}

#[derive(Debug)]
pub struct AttentionLease {
    request_id: String,
    epoch: u64,
    claim: Option<(String, u64)>,
    resolved: bool,
}

impl AttentionLease {
    pub fn new(request_id: String) -> Self {
        Self {
            request_id,
            epoch: 0,
            claim: None,
            resolved: false,
        }
    }

    pub fn claim(
        &mut self,
        client_id: &str,
        request: &AttentionClaim,
        now_ms: u64,
    ) -> Result<AttentionClaimed, ErrorCode> {
        if request.request_id != self.request_id || self.resolved {
            return Err(ErrorCode::NotFound);
        }
        if let Some(epoch) = request.claim_epoch {
            self.check(client_id, epoch, now_ms)?;
        } else {
            if self
                .claim
                .as_ref()
                .is_some_and(|(_, expires)| now_ms < *expires)
            {
                return Err(ErrorCode::Conflict);
            }
            self.epoch = self.epoch.checked_add(1).ok_or(ErrorCode::Capacity)?;
        }
        let expires_at_ms = now_ms.saturating_add(ATTENTION_TTL_MS);
        self.claim = Some((client_id.into(), expires_at_ms));
        Ok(AttentionClaimed {
            claim_epoch: self.epoch,
            expires_at_ms,
        })
    }

    pub fn respond(
        &mut self,
        client_id: &str,
        response: &AttentionResponse,
        now_ms: u64,
    ) -> Result<(), ErrorCode> {
        if response.request_id != self.request_id {
            return Err(ErrorCode::NotFound);
        }
        self.check(client_id, response.claim_epoch, now_ms)?;
        self.resolved = true;
        self.claim = None;
        Ok(())
    }

    pub fn timeout(
        &mut self,
        request: &AttentionTimeout,
        now_ms: u64,
        deadline_at_ms: u64,
        on_silence: Option<AttentionOutcome>,
        irreversible: bool,
    ) -> Result<AttentionOutcome, ErrorCode> {
        if request.request_id != self.request_id {
            return Err(ErrorCode::NotFound);
        }
        if self.resolved || request.claim_epoch.is_some_and(|epoch| epoch != self.epoch) {
            return Err(ErrorCode::StaleClaim);
        }
        if now_ms < deadline_at_ms
            || self
                .claim
                .as_ref()
                .is_some_and(|(_, expires)| now_ms < *expires)
        {
            return Err(ErrorCode::Conflict);
        }
        let outcome = on_silence.ok_or(ErrorCode::InvalidParams)?;
        if irreversible && outcome == AttentionOutcome::Proceed {
            return Err(ErrorCode::InvalidParams);
        }
        self.resolved = true;
        self.claim = None;
        Ok(outcome)
    }

    fn check(&self, client_id: &str, epoch: u64, now_ms: u64) -> Result<(), ErrorCode> {
        if self.resolved
            || epoch != self.epoch
            || self
                .claim
                .as_ref()
                .is_none_or(|(owner, expires)| owner != client_id || now_ms >= *expires)
        {
            return Err(ErrorCode::StaleClaim);
        }
        Ok(())
    }
}

pub fn check_acceptance_key(
    expected: &AcceptanceKey,
    current: &AcceptanceKey,
) -> Result<(), ProtocolError> {
    if expected != current {
        return Err(ProtocolError::with_data(
            ErrorCode::Conflict,
            json!({"current_key": current}),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxRead {
    pub ids: Vec<String>,
    pub dedup_key: Option<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxAck {
    pub ids: Vec<String>,
    pub dedup_key: Option<String>,
    pub idempotency_key: Option<String>,
}

wire_enum!(NotificationFact { Seen => "seen", Dismissed => "dismissed", Acted => "acted" });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyAck {
    pub id: String,
    pub fact: NotificationFact,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadReceipt {
    pub receipt_id: String,
    pub client_id: String,
    pub read_at_ms: u64,
}

#[derive(Debug, Default)]
pub struct Acknowledgements {
    inbox_read: HashSet<String>,
    inbox_ack: HashSet<String>,
    notifications: HashSet<(String, NotificationFact)>,
    receipts: HashMap<(String, String), u64>,
}

impl Acknowledgements {
    pub fn read_inbox(&mut self, request: InboxRead) {
        self.inbox_read.extend(request.ids);
    }

    pub fn ack_inbox(&mut self, request: InboxAck) {
        self.inbox_ack.extend(request.ids);
    }

    pub fn ack_notification(&mut self, request: NotifyAck) -> bool {
        self.notifications.insert((request.id, request.fact))
    }

    pub fn read_receipt(&mut self, receipt: ReadReceipt) {
        self.receipts
            .entry((receipt.receipt_id, receipt.client_id))
            .or_insert(receipt.read_at_ms);
    }

    pub fn inbox_status(&self, id: &str) -> (bool, bool) {
        (self.inbox_read.contains(id), self.inbox_ack.contains(id))
    }

    pub fn notification_has(&self, id: &str, fact: NotificationFact) -> bool {
        self.notifications.contains(&(id.into(), fact))
    }

    pub fn receipt_read_at(&self, receipt_id: &str, client_id: &str) -> Option<u64> {
        self.receipts
            .get(&(receipt_id.into(), client_id.into()))
            .copied()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    pub accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interrupted {
    pub interrupt_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxReadResult {
    pub unread_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionAnswered {
    pub outcome: AttentionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionTimedOut {
    pub default_action: AttentionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionAsk {
    pub request_id: String,
    pub message_key: String,
    pub message_args: Vec<String>,
    pub deadline_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtensionUiRequest {
    pub method: String,
    pub message_key: String,
    pub message_args: Vec<super::errors::MessageArg>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtensionUiResponse {
    pub cancelled: bool,
    pub value: Option<Value>,
}
