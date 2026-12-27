//! Request and result DTOs for Work mutations and interactive session turns.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::errors::{ErrorCode, ProtocolError};
use super::foreground::FocusSlot;
use super::partitions::HandoffPacket;

mod approval;

pub use approval::{
    ApprovalBatchItem, ApprovalBatchOutcome, ApprovalBinding, ApprovalCas, ApprovalDecide,
    ApprovalDecideBatch, ApprovalDecided, ApprovalDecision, ApprovalGate, ApprovalGrantRevoked,
    ApprovalPayload, ApprovalRequest, ApprovalRevokeGrant, ApprovalState, GrantPreview,
    GrantRevoked, RecoveryAction, RecoveryProposal, Reversibility, RiskLevel, SecretUse,
    StandingGrant,
};

/// Lifetime of an active focus lease in milliseconds.
pub const FOCUS_TTL_MS: u64 = 600_000;
/// Client renewal interval for a focus lease in milliseconds.
pub const FOCUS_RENEW_MS: u64 = 60_000;
/// Lifetime of an attention claim in milliseconds.
pub const ATTENTION_TTL_MS: u64 = 60_000;
/// Client heartbeat interval for attention claims in milliseconds.
pub const ATTENTION_HEARTBEAT_MS: u64 = 20_000;
/// Retention window for replaying prior mutation results in milliseconds.
pub const IDEMPOTENCY_RETENTION_MS: u64 = 86_400_000;

wire_enum!("Mutation commands accepted by the Work control plane.", WorkCommand {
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

impl WorkCommand {
    /// Reports whether the command operates on a live Work acceptance record.
    pub const fn is_live_acceptance(self) -> bool {
        matches!(
            self,
            Self::AcceptanceSubmit
                | Self::AcceptanceProve
                | Self::AcceptanceReplan
                | Self::AcceptanceCloseOrReconcile
                | Self::AcceptanceAcceptUnverified
        )
    }
}

wire_enum!("Known progress of a submitted mutation from the client's perspective.", WriteState {
    Held => "held",
    Committed => "committed",
    Failed => "failed",
    Unknown => "unknown",
});

impl WriteState {
    /// Marks an in-flight write unknown after loss of the connection.
    pub fn after_disconnect(self) -> Self {
        match self {
            Self::Held => Self::Unknown,
            state => state,
        }
    }
}

/// Evidence binding between a Work submission, criteria, artifacts, and its verifier.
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

/// Work mutation with expected revisions, evidence bindings, and an idempotency key.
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
    /// Checks required bindings and confirmation fields before the server dispatches the mutation.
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

    /// Rejects a command against a stale repair generation and returns the current generation.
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

/// Identifier and initial state returned when a Work mutation is accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAccepted {
    pub command_id: String,
    pub state: WriteState,
    pub server_time_ms: u64,
    pub trace_id: String,
}

/// Attachment carried by a prompt request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptAttachment {
    pub attachment_ref: String,
    pub media_type: String,
}

/// The conversation shown to the sender. PM Home and Agent can both have
/// an empty Work lease, so an epoch on its own cannot identify the recipient.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConversationScope {
    Agent,
    PmHome,
    Work { work_uid: String },
}

/// User prompt and attachments for a specific session and expected focus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPrompt {
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_scope: Option<ConversationScope>,
    pub text: String,
    pub attachments: Vec<PromptAttachment>,
    pub expected_focus_epoch: u64,
    pub idempotency_key: String,
}

/// Turn identifier returned for an accepted prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptAccepted {
    pub turn_id: String,
    pub accepted_seq: u64,
    pub server_time_ms: u64,
    pub trace_id: String,
}

/// Request to compact the selected session's context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCompact {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub expected_focus_epoch: u64,
    pub idempotency_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_instructions: Option<String>,
}

/// Explicit recovery choice for an interrupted chat task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRecover {
    pub session_id: String,
    pub action: String,
    pub expected_focus_epoch: u64,
    pub expected_last_message: String,
    pub idempotency_key: String,
}

/// Outcome of an explicit recovery choice (`session.recover`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecoverResult {
    pub accepted: bool,
    pub action: String,
    pub has_images: bool,
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message: Option<String>,
}

/// Result of a committed manual compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCompacted {
    pub summary: String,
    pub tokens_before: u64,
    #[serde(deserialize_with = "super::required_option")]
    pub estimated_tokens_after: Option<u64>,
}

/// Request to prepare the current or explicitly selected Work handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionHandoff {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub expected_focus_epoch: u64,
    pub idempotency_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_uid: Option<String>,
}

/// Result of preparing a session handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHandoffResult {
    pub handoff: HandoffPacket,
}

/// Request to interrupt the specified active session turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInterrupt {
    pub session_id: String,
    pub idempotency_key: String,
    /// Older clients can still interrupt the whole session. Desktop binds
    /// the button to the exact turn and conversation visible in its window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_scope: Option<ConversationScope>,
}

/// Request to assign the active focus slot to a client and Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusUse {
    pub work_uid: String,
    pub expected_focus_epoch: u64,
    pub idempotency_key: Option<String>,
}

/// Request to extend the currently held focus lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusRenew {
    pub expected_focus_epoch: u64,
    pub idempotency_key: Option<String>,
}

/// Request to release a focus lease at the expected epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusRelease {
    pub expected_focus_epoch: u64,
    pub idempotency_key: Option<String>,
}

/// Acknowledgment that a focus lease has been released.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusReleased {
    pub released: bool,
    pub focus_epoch: u64,
}

/// Manages the active focus owner, revision, and expiry time.
#[derive(Debug, Default)]
pub struct FocusLease {
    epoch: u64,
    slot: Option<FocusSlot>,
}

impl FocusLease {
    /// Acquires a new focus lease or updates its holder under the supplied conditions.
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

    /// Extends a valid lease held by the requesting client.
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

    /// Releases the lease only when the client and epoch still match.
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

    /// Validates a focus lease against the supplied owner, Work, epoch, and time.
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

/// Request to acquire or renew attention ownership for a pending question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionClaim {
    pub request_id: String,
    pub claim_epoch: Option<u64>,
    pub idempotency_key: Option<String>,
}

/// Granted attention claim epoch and expiry time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionClaimed {
    pub claim_epoch: u64,
    pub expires_at_ms: u64,
}

wire_enum!("Allowed outcomes for a pending attention request.", AttentionOutcome {
    Answer => "answer",
    Later => "later",
    Delegate => "delegate",
    Proceed => "proceed",
    Decline => "decline",
});

/// Outcome and optional answer sent by the current attention claimant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionResponse {
    pub request_id: String,
    pub claim_epoch: u64,
    pub outcome: AttentionOutcome,
    pub answer: Option<String>,
    pub idempotency_key: Option<String>,
}

/// Request to resolve unanswered attention after the deadline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionTimeout {
    pub request_id: String,
    pub claim_epoch: Option<u64>,
    pub idempotency_key: Option<String>,
}

/// Manages exclusive ownership and completion of an attention request.
#[derive(Debug)]
pub struct AttentionLease {
    request_id: String,
    epoch: u64,
    claim: Option<(String, u64)>,
    resolved: bool,
}

impl AttentionLease {
    /// Creates an unresolved attention request with no current claimant.
    pub fn new(request_id: String) -> Self {
        Self {
            request_id,
            epoch: 0,
            claim: None,
            resolved: false,
        }
    }

    /// Acquires available attention or renews the client's valid claim.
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

    /// Validates claim ownership and resolves the request.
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

    /// Applies the configured silence outcome once the deadline and any active claim expire.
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

/// Requires the requested acceptance key to match the current evidence binding.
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

/// Records that an inbox item was opened by a client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxRead {
    pub ids: Vec<String>,
    pub dedup_key: Option<String>,
    pub idempotency_key: Option<String>,
}

/// Acknowledges an inbox item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxAck {
    pub ids: Vec<String>,
    pub dedup_key: Option<String>,
    pub idempotency_key: Option<String>,
}

wire_enum!("Client actions recorded against a notification.", NotificationFact {
    Seen => "seen",
    Dismissed => "dismissed",
    Acted => "acted",
});

/// Records a client action against a specific notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyAck {
    pub id: String,
    pub fact: NotificationFact,
    pub idempotency_key: Option<String>,
}

/// Read acknowledgment for a receipt and client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadReceipt {
    pub receipt_id: String,
    pub client_id: String,
    pub read_at_ms: u64,
}

/// Stores client acknowledgment state for inbox entries, notifications, and receipts.
#[derive(Debug, Default)]
pub struct Acknowledgements {
    inbox_read: HashSet<String>,
    inbox_ack: HashSet<String>,
    notifications: HashSet<(String, NotificationFact)>,
    receipts: HashMap<(String, String), u64>,
}

impl Acknowledgements {
    /// Marks the specified inbox entry as read.
    pub fn read_inbox(&mut self, request: InboxRead) {
        self.inbox_read.extend(request.ids);
    }

    /// Acknowledges the specified inbox entry.
    pub fn ack_inbox(&mut self, request: InboxAck) {
        self.inbox_ack.extend(request.ids);
    }

    /// Records a notification fact and reports whether it was newly added.
    pub fn ack_notification(&mut self, request: NotifyAck) -> bool {
        self.notifications.insert((request.id, request.fact))
    }

    /// Stores a client read acknowledgment for a receipt.
    pub fn read_receipt(&mut self, receipt: ReadReceipt) {
        self.receipts
            .entry((receipt.receipt_id, receipt.client_id))
            .or_insert(receipt.read_at_ms);
    }

    /// Returns the read and acknowledgment flags for an inbox item.
    pub fn inbox_status(&self, id: &str) -> (bool, bool) {
        (self.inbox_read.contains(id), self.inbox_ack.contains(id))
    }

    /// Checks whether the given notification has the specified acknowledgment fact.
    pub fn notification_has(&self, id: &str, fact: NotificationFact) -> bool {
        self.notifications.contains(&(id.into(), fact))
    }

    /// Returns the recorded receipt read time for the given client, in milliseconds.
    pub fn receipt_read_at(&self, receipt_id: &str, client_id: &str) -> Option<u64> {
        self.receipts
            .get(&(receipt_id.into(), client_id.into()))
            .copied()
    }
}

/// Acknowledgment that the requested action was accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    pub accepted: bool,
}

/// Acknowledgment of a turn interruption.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interrupted {
    pub interrupt_seq: u64,
}

/// Read-state response for an inbox operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxReadResult {
    pub unread_count: u32,
}

/// Acknowledgment that an attention response was accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionAnswered {
    pub outcome: AttentionOutcome,
}

/// Acknowledgment that the unattended request reached its silence outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionTimedOut {
    pub default_action: AttentionOutcome,
}

/// Question or decision request sent to an attention client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionAsk {
    pub request_id: String,
    pub message_key: String,
    pub message_args: Vec<String>,
    pub deadline_at_ms: u64,
}

/// Interaction requested by an extension through the control-plane UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtensionUiRequest {
    pub method: String,
    pub message_key: String,
    pub message_args: Vec<super::errors::MessageArg>,
}

/// Client response correlated with an extension UI request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtensionUiResponse {
    pub cancelled: bool,
    pub value: Option<Value>,
}
