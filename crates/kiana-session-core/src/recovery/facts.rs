use serde::{Deserialize, Serialize};

use super::checkpoint::sha256_hex;
use super::{
    ContextSource, DeadLetter, EffectClass, EnvErrorKind, ExecutionFact, ExecutionKey,
    ExecutionResult, ProposalBinding, ProposalReason, RecoveryProposal, ResumeBindingCheck,
    TranscriptEntryFact, UnknownReason, WorkContextCheckpointV2, WorkContextCheckpointV3,
    json_string,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum RecoveryTrigger {
    Startup { process_lost: bool },
    Reconnect { network_lost: bool },
    UserResume { work_uid: String },
    BackgroundSweep,
}

impl RecoveryTrigger {
    pub(super) fn includes(&self, work_uid: &str) -> bool {
        !matches!(self, Self::UserResume { work_uid: target } if target != work_uid)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryPhase {
    ApprovalFacts,
    RunReconcile,
    DanglingRepair,
    ContextRebuild,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryMode {
    #[default]
    ResumeForward,
    RebuildContext,
    RestoreWorkspace,
    ReplayUserPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryFacts {
    pub now_ms: u64,
    pub trigger: RecoveryTrigger,
    pub approvals: Vec<ApprovalFact>,
    /// A durable snapshot for recovery. The owning runtime excludes live executors.
    pub executions: Vec<ExecutionFact>,
    pub runs: Vec<RunFact>,
    pub transcript: TranscriptFacts,
    pub background: Vec<BackgroundFact>,
    pub lease: LeaseView,
}

impl RecoveryFacts {
    pub fn to_json_string(&self) -> String {
        json_string(self)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseView {
    pub owned: bool,
    /// The epoch carried by the prospective writer.
    pub owner_epoch: u64,
    /// The epoch read from the authoritative lease.
    pub current_owner_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSource {
    Approval,
    Execution,
    Ledger,
    Transcript,
    Background,
    Lease,
}

/// Opaque citation of a durable record. Hash the record locator at the input boundary.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EvidenceLocator {
    pub source: EvidenceSource,
    #[serde(deserialize_with = "read_digest")]
    record_digest: String,
}

fn read_digest<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let digest = String::deserialize(deserializer)?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    {
        return Err(serde::de::Error::custom(
            "expected a lowercase SHA-256 digest",
        ));
    }
    Ok(digest)
}

impl EvidenceLocator {
    pub fn new(source: EvidenceSource, record_locator: &str) -> Self {
        Self {
            source,
            record_digest: sha256_hex(record_locator.as_bytes()),
        }
    }

    pub fn record_digest(&self) -> &str {
        &self.record_digest
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalBinding {
    pub args_digest: String,
    pub resource_scope: String,
    pub policy_version: String,
    pub profile_hash: String,
    pub permission_mode: String,
}

impl ApprovalBinding {
    pub(super) fn matches(&self, key: &ExecutionKey, current: Option<&Self>) -> bool {
        current == Some(self)
            && self.args_digest == key.args_digest
            && [
                &self.resource_scope,
                &self.policy_version,
                &self.profile_hash,
                &self.permission_mode,
            ]
            .into_iter()
            .all(|value| !value.is_empty())
    }
}

/// The broker's folded status joined with the binding recomputed by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalFact {
    pub approval_id: String,
    pub key: ExecutionKey,
    pub status: ApprovalStatus,
    pub expires_at_ms: u64,
    pub binding: ApprovalBinding,
    pub current_binding: Option<ApprovalBinding>,
    pub evidence: EvidenceLocator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalKind {
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
    InterruptedNetwork,
    NeedsManualReconciliation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTerminalFact {
    pub terminal_seq: u64,
    pub kind: TerminalKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFact {
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,
    pub run_seq: u64,
    pub revision: u64,
    pub owner_epoch: u64,
    pub terminal: Option<RunTerminalFact>,
    pub plan_hash: String,
    pub resume_binding: Option<ResumeBindingCheck>,
    pub provider_network_attempts: u8,
    pub dead_letter: Option<DeadLetter>,
    pub evidence: EvidenceLocator,
    /// Display metadata only.
    pub created_at_ms: u64,
    /// Display metadata only.
    pub finished_at_ms: Option<u64>,
}

impl RunFact {
    pub(super) fn proposal_binding(&self) -> ProposalBinding {
        ProposalBinding {
            work_uid: self.work_uid.clone(),
            run_id: self.run_id.clone(),
            run_seq: self.run_seq,
            terminal_seq: self.terminal.as_ref().map(|terminal| terminal.terminal_seq),
            epoch: self.owner_epoch,
            plan_hash: self.plan_hash.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Succeeded,
    Failed,
    NotExecuted,
    OutcomeUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptCallFact {
    pub key: ExecutionKey,
    pub effect: EffectClass,
    /// None represents a dangling call.
    pub outcome: Option<ToolOutcome>,
    pub evidence: EvidenceLocator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum TranscriptRunState {
    /// Durable completion evidence precedes the ledger finish transaction.
    ReadyToFinalize { kind: TerminalKind },
    /// A projection claiming that a ledger terminal already exists.
    Terminal { terminal: RunTerminalFact },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptRunFact {
    pub run_id: String,
    pub state: TranscriptRunState,
    pub evidence: EvidenceLocator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "entry_id")]
pub enum UserPromptFact {
    Interrupted(String),
    ReplayIntent(String),
    ReplayDispatched(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptFacts {
    pub works: Vec<WorkTranscriptFacts>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkTranscriptFacts {
    pub work_uid: String,
    pub work_id: String,
    pub mode: RecoveryMode,
    pub entries: Vec<TranscriptEntryFact>,
    pub calls: Vec<TranscriptCallFact>,
    pub runs: Vec<TranscriptRunFact>,
    /// Checkpoints in durable append order.
    pub checkpoints_v3: Vec<WorkContextCheckpointV3>,
    /// Checkpoints in durable append order.
    pub checkpoints_v2: Vec<WorkContextCheckpointV2>,
    pub user_prompt: Option<UserPromptFact>,
    pub workspace_checkpoint_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalReceipt {
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,
    pub run_seq: u64,
    pub terminal: RunTerminalFact,
    pub owner_epoch: u64,
    pub challenges_acceptance: bool,
    pub evidence: EvidenceLocator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum BackgroundState {
    Queued,
    Dispatched,
    Terminal { terminal_seq: u64, notified: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTaskFact {
    pub task_id: String,
    pub owner_epoch: u64,
    pub work_backed: bool,
    pub attempts: u8,
    pub state: BackgroundState,
    pub evidence: EvidenceLocator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum BackgroundFact {
    RunResult(TerminalReceipt),
    Task(BackgroundTaskFact),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LateResultReason {
    StaleRun,
    DuplicateTerminal,
    StaleEpoch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LateResultArchived {
    pub receipt: TerminalReceipt,
    pub reason: LateResultReason,
    pub archived_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceConflictKind {
    ApprovalVsLedger,
    ApprovalVsExecution,
    ApprovalVsTranscript,
    ApprovalVsReceipt,
    LedgerVsTranscript,
    ExecutionVsTranscript,
    InconsistentExecution,
    InconsistentApproval,
    InconsistentLedger,
    InconsistentTranscript,
    LedgerVsReceipt,
    ReceiptVsTranscript,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceConflict {
    pub kind: SourceConflictKind,
    pub evidence: [EvidenceLocator; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAudit {
    LeaseUnowned,
    StaleOwnerEpoch { observed: u64, current: u64 },
    RecoveryInputIncomplete,
    RejectedCheckpoint,
    DispatchPersistenceFailed { error: EnvErrorKind },
    TranscriptResultMissing,
    BackgroundOutcomeUnknown,
    ReplayAlreadyDispatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationCause {
    SourceConflict,
    OutcomeUnknown,
    DeadLetter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyntheticResultReason {
    ApprovalDenied,
    ApprovalExpired,
    Undispatched,
    DispatchedWithoutResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "action")]
pub enum RecoveryAction {
    HoldPendingApproval {
        approval_id: String,
    },
    ExpireApproval {
        approval_id: String,
        key: ExecutionKey,
    },
    /// The consumer must atomically claim this key in the approval/dispatch store.
    ResumeApprovedExecution {
        approval_id: String,
        key: ExecutionKey,
        guard: ApprovedExecutionGuard,
    },
    MarkOutcomeUnknown {
        key: ExecutionKey,
        reason: UnknownReason,
    },
    SynthesizeToolResult {
        key: ExecutionKey,
        outcome: ToolOutcome,
        effect: EffectClass,
        reason: SyntheticResultReason,
        synthesized: bool,
        evidence: EvidenceLocator,
    },
    RestoreRecordedToolResult {
        key: ExecutionKey,
        result: ExecutionResult,
    },
    FinalizeRun {
        binding: ProposalBinding,
        expected_revision: u64,
        terminal: TerminalKind,
        evidence: EvidenceLocator,
    },
    /// Append history once per receipt identity without changing ledger or acceptance.
    ArchiveLateResult {
        archive: LateResultArchived,
    },
    NeedsManualReconciliation {
        binding: ProposalBinding,
        expected_revision: u64,
        cause: ReconciliationCause,
        freeze_new_writes: bool,
    },
    MarkBackgroundNeverStarted {
        task_id: String,
    },
    NotifyBackgroundTerminal {
        task_id: String,
        terminal_seq: u64,
    },
    ResumeForward {
        binding: ProposalBinding,
        expected_revision: u64,
    },
    /// The executor persists intent and dispatch markers before replaying this entry.
    ReplayUserPrompt {
        binding: ProposalBinding,
        entry_id: String,
    },
    /// The runtime projects the selected baseline after applying the planned repairs.
    RebuildContext {
        work_uid: String,
        source: ContextSource,
    },
    Propose {
        proposal: RecoveryProposal,
    },
    Audit {
        diagnostic: RecoveryAudit,
        evidence: Option<EvidenceLocator>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedExecutionGuard {
    pub run: ProposalBinding,
    pub expected_revision: u64,
    pub expires_at_ms: u64,
    pub binding: ApprovalBinding,
}

impl RecoveryAction {
    /// Work state or recovery journal mutation. Proposals and diagnostics are projections here.
    pub fn requires_write(&self) -> bool {
        !matches!(
            self,
            Self::HoldPendingApproval { .. }
                | Self::RebuildContext { .. }
                | Self::Propose { .. }
                | Self::Audit { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NondeterminismSource {
    ModelSampling,
    TimeAndRandomness,
    ExternalState,
    ToolAndBinaryVersions,
    FilesystemState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryProposalSummary {
    pub action: super::RecoveryProposalAction,
    pub reason: ProposalReason,
    pub evidence: Vec<EvidenceLocator>,
}

/// Ephemeral projection with typed diagnostics and opaque evidence citations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReport {
    pub ephemeral: bool,
    pub trigger: RecoveryTriggerSummary,
    pub nondeterminism_sources: [NondeterminismSource; 5],
    pub planned_write_count: usize,
    pub diagnostics: Vec<RecoveryAudit>,
    pub proposals: Vec<RecoveryProposalSummary>,
    pub conflicts: Vec<SourceConflict>,
    pub dead_letters: Vec<DeadLetterSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeadLetterSummary {
    pub attempts: u8,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub evidence: EvidenceLocator,
}

impl RecoveryReport {
    pub fn to_json_string(&self) -> String {
        json_string(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum RecoveryTriggerSummary {
    Startup { process_lost: bool },
    Reconnect { network_lost: bool },
    UserResume,
    BackgroundSweep,
}

impl From<&RecoveryTrigger> for RecoveryTriggerSummary {
    fn from(trigger: &RecoveryTrigger) -> Self {
        match *trigger {
            RecoveryTrigger::Startup { process_lost } => Self::Startup { process_lost },
            RecoveryTrigger::Reconnect { network_lost } => Self::Reconnect { network_lost },
            RecoveryTrigger::UserResume { .. } => Self::UserResume,
            RecoveryTrigger::BackgroundSweep => Self::BackgroundSweep,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkRecoveryPlan {
    pub phases_executed: [RecoveryPhase; 4],
    /// The applying runtime must recheck this lease epoch before any planned write.
    pub write_epoch: Option<u64>,
    pub actions: Vec<RecoveryAction>,
    pub conflicts: Vec<SourceConflict>,
    pub report: RecoveryReport,
}

impl WorkRecoveryPlan {
    pub fn to_json_string(&self) -> String {
        json_string(self)
    }
}
