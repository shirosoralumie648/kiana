use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::WireState;
use super::commands::{AcceptanceKey, ApprovalRequest};
use super::errors::ErrorCode;
use super::foreground::{AcceptanceView, InboxCounts, ReceiptStatus, WorkLifecycle};

pub const READ_PARTITION_COUNT: usize = 17;
pub const READ_METHOD_COUNT: usize = 19;
pub const MAX_PAGE_LIMIT: u32 = 200;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadParams {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
    pub etag: Option<String>,
    pub as_of_seq: Option<u64>,
}

impl ReadParams {
    pub fn effective_limit(&self, default: u32) -> u32 {
        self.limit.unwrap_or(default).clamp(1, MAX_PAGE_LIMIT)
    }

    pub fn check_retention(&self, earliest_seq: u64) -> Result<(), super::errors::ProtocolError> {
        if self.as_of_seq.is_some_and(|seq| seq < earliest_seq) {
            return Err(super::errors::ProtocolError::with_data(
                ErrorCode::RetentionExpired,
                serde_json::json!({"earliest_seq": earliest_seq}),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkReadParams {
    pub work_uid: String,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptReadParams {
    pub work_uid: String,
    pub receipt_id: String,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptsListParams {
    pub work_uid: String,
    pub status: Option<ReceiptStatus>,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactsListParams {
    pub work_uid: String,
    pub state: Option<FactState>,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCandidatesParams {
    pub work_uid: String,
    pub state: Option<MemoryCandidateState>,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileReadParams {
    pub work_uid: String,
    pub run_id: String,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageMeta {
    pub as_of_seq: u64,
    pub etag: String,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadPage<T> {
    pub items: Vec<T>,
    #[serde(flatten)]
    pub meta: PageMeta,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadView<T> {
    pub view: T,
    pub as_of_seq: u64,
    pub etag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotModified {
    pub not_modified: bool,
    pub as_of_seq: u64,
    pub etag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReadResult<T> {
    View(ReadView<T>),
    NotModified(NotModified),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReadPageResult<T> {
    Page(ReadPage<T>),
    NotModified(NotModified),
}

wire_enum!(MustNotChangeKind {
    Active => "active",
    Tombstone => "tombstone",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MustNotChange {
    pub constraint_id: String,
    pub intent_revision: u64,
    pub change: WireState<MustNotChangeKind>,
    pub constraint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalContract {
    pub objective: String,
    pub intent_revision: u64,
    pub must_not: Vec<MustNotChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkHeader {
    pub work_uid: String,
    pub revision: u64,
    pub owner_epoch: u64,
    pub contract_hash: String,
    pub lifecycle: WireState<WorkLifecycle>,
    pub reference: String,
    pub goal_contract: GoalContract,
}

wire_enum!(PlanNodeState {
    Pending => "Pending",
    Ready => "Ready",
    Running => "Running",
    Blocked => "Blocked",
    Submitted => "Submitted",
    Complete => "Complete",
    Cancelled => "Cancelled",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanNodeView {
    pub node_id: String,
    pub title: String,
    pub state: WireState<PlanNodeState>,
    pub prerequisites: Vec<String>,
    pub child_work_uid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressView {
    pub completed: u32,
    pub total: u32,
    pub blocked: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanFrontier {
    pub work_uid: String,
    pub graph_rev: u64,
    pub graph_hash: String,
    pub nodes: Vec<PlanNodeView>,
    pub progress: ProgressView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDiffParams {
    pub work_uid: String,
    pub from_revision: u64,
    pub to_revision: u64,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDiff {
    pub from_revision: u64,
    pub to_revision: u64,
    pub added: Vec<PlanNodeView>,
    pub removed: Vec<String>,
    pub changed: Vec<PlanNodeView>,
    pub truncated: bool,
    pub summary_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub decision_id: String,
    pub work_uid: String,
    pub round: u64,
    pub reason_code: String,
    pub selected_refs: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub decided_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub receipt_id: String,
    pub work_uid: String,
    pub run_id: String,
    pub status: WireState<ReceiptStatus>,
    pub objective: String,
    pub summary: String,
    pub artifact_refs: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub unknowns: Vec<String>,
    pub limitations: Vec<String>,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
}

wire_enum!(EvidenceStatus {
    Available => "Available",
    Moved => "Moved",
    Stale => "Stale",
    Missing => "Missing",
});

wire_enum!(EvidenceVerdict {
    Verified => "Verified",
    Failed => "Failed",
    Unverifiable => "Unverifiable",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceHandle {
    pub evidence_id: String,
    pub status: WireState<EvidenceStatus>,
    pub observed_version: String,
    pub source_version: String,
    pub verdict: WireState<EvidenceVerdict>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewRequest {
    Text { max_bytes: u32 },
    Diff { max_bytes: u32 },
    Image { max_dimension: u32 },
    Pdf { max_pages: u32 },
}

impl PreviewRequest {
    pub fn validate(&self, has_cursor: bool) -> Result<(), ErrorCode> {
        let (requested, maximum) = match *self {
            Self::Text { max_bytes } => (max_bytes, if has_cursor { 65_536 } else { 4096 }),
            Self::Diff { max_bytes } => (max_bytes, 65_536),
            Self::Image { max_dimension } => (max_dimension, 4096),
            Self::Pdf { max_pages } => (max_pages, 32),
        };
        if (1..=maximum).contains(&requested) {
            Ok(())
        } else {
            Err(ErrorCode::InvalidParams)
        }
    }
}

/// Resolve a stored evidence path inside a workspace. All inaccessible paths
/// share the same result, including paths that escape through a symlink.
pub fn evidence_path(workspace: &Path, relative: &str) -> Result<PathBuf, ErrorCode> {
    let relative_path = Path::new(relative);
    if relative.is_empty()
        || relative.contains(['\\', ':', '\0'])
        || relative_path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(ErrorCode::NotFound);
    }
    let root = workspace.canonicalize().map_err(|_| ErrorCode::NotFound)?;
    let candidate = root
        .join(relative_path)
        .canonicalize()
        .map_err(|_| ErrorCode::NotFound)?;
    if !candidate.starts_with(&root) || !candidate.is_file() {
        return Err(ErrorCode::NotFound);
    }
    Ok(candidate)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewResponse {
    Text {
        content: String,
        truncated: bool,
    },
    Diff {
        hunks: Vec<String>,
        truncated: bool,
    },
    Image {
        bytes_ref: String,
        width: u32,
        height: u32,
    },
    Pdf {
        pages: u32,
        bytes_ref: String,
    },
    TooLarge {
        limit: u64,
        actual: u64,
    },
    Unsupported {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidencePreviewParams {
    pub work_uid: String,
    pub evidence_id: String,
    pub view: PreviewRequest,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidencePreview {
    pub evidence: EvidenceHandle,
    pub preview: Option<PreviewResponse>,
}

wire_enum!(FactState {
    Current => "Current",
    Historical => "Historical",
    Unknown => "Unknown",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactVersion {
    pub fact_id: String,
    pub version: u64,
    pub state: WireState<FactState>,
    pub needs_review: bool,
    pub evidence_refs: Vec<String>,
}

wire_enum!(AcceptanceReason {
    CriteriaMissing => "CriteriaMissing",
    CriteriaNotEvaluable => "CriteriaNotEvaluable",
    CriteriaChanged => "CriteriaChanged",
    TestSourceModified => "TestSourceModified",
    TestSourceChanged => "TestSourceChanged",
    TestSourceUnavailable => "TestSourceUnavailable",
    TestWeakened => "TestWeakened",
    ArtifactChanged => "ArtifactChanged",
    ArtifactDiverged => "ArtifactDiverged",
    EnvironmentDrift => "EnvironmentDrift",
    RunnerUntrusted => "RunnerUntrusted",
    EvidenceMismatch => "EvidenceMismatch",
    TestsFailed => "TestsFailed",
    TestsFlaky => "TestsFlaky",
    NoPatchControlFailed => "NoPatchControlFailed",
    VerifierDisagreement => "VerifierDisagreement",
    VerifierLimited => "VerifierLimited",
    JudgeUnparseable => "JudgeUnparseable",
    BudgetExhausted => "BudgetExhausted",
    SubmissionBudgetExhausted => "SubmissionBudgetExhausted",
    Stale => "Stale",
    Superseded => "Superseded",
    PolicyBlock => "PolicyBlock",
    CannotComplete => "CannotComplete",
    Disputed => "Disputed",
    LegacyRecord => "LegacyRecord",
});

wire_enum!(FindingSeverity { P0 => "P0", P1 => "P1", P2 => "P2", P3 => "P3" });
wire_enum!(AcceptanceDecider {
    Gate => "Gate",
    UserOverride => "UserOverride",
    ManualReconciliation => "ManualReconciliation",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceFinding {
    pub severity: WireState<FindingSeverity>,
    pub message_key: String,
    pub message_args: Vec<String>,
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceSnapshot {
    pub acceptance_key: Option<AcceptanceKey>,
    #[serde(flatten)]
    pub acceptance: AcceptanceView,
    pub tested_sha: Option<String>,
    pub accepted_sha: Option<String>,
    pub reasons: Vec<WireState<AcceptanceReason>>,
    pub findings: Vec<AcceptanceFinding>,
    pub decider: Option<WireState<AcceptanceDecider>>,
    pub deadline_at_ms: Option<u64>,
}

wire_enum!(InboxKind {
    Approval => "approval",
    Attention => "attention",
    Acceptance => "acceptance",
    Notification => "notification",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItem {
    pub id: String,
    pub work_uid: String,
    pub kind: WireState<InboxKind>,
    pub dedup_key: String,
    pub message_key: String,
    pub message_args: Vec<String>,
    pub read: bool,
    pub acknowledged: bool,
    pub detail_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxReadParams {
    pub kind: Option<InboxKind>,
    pub read: Option<bool>,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxList {
    pub items: Vec<InboxItem>,
    pub counts: InboxCounts,
    #[serde(flatten)]
    pub meta: PageMeta,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxListCounts {
    pub counts: InboxCounts,
    pub as_of_seq: u64,
    pub etag: String,
}

wire_enum!(BudgetThreshold {
    Normal => "normal",
    Half => "half",
    NearLimit => "near_limit",
    Exhausted => "exhausted",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetNode {
    pub budget_id: String,
    pub used_micro_usd: u64,
    pub limit_micro_usd: Option<u64>,
    pub threshold: WireState<BudgetThreshold>,
    pub children: Vec<BudgetNode>,
}

impl BudgetThreshold {
    pub fn for_usage(used: u64, limit: Option<u64>) -> Self {
        let Some(limit) = limit else {
            return Self::Normal;
        };
        let used = u128::from(used) * 10;
        let limit = u128::from(limit);
        if used >= limit * 10 {
            Self::Exhausted
        } else if used >= limit * 8 {
            Self::NearLimit
        } else if used >= limit * 5 {
            Self::Half
        } else {
            Self::Normal
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetSnapshot {
    pub work_uid: String,
    pub root: BudgetNode,
}

wire_enum!(MemoryCandidateState {
    Proposed => "Proposed",
    Promoted => "Promoted",
    Discarded => "Discarded",
    Invalidated => "Invalidated",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCandidate {
    pub candidate_id: String,
    pub state: WireState<MemoryCandidateState>,
    pub source_refs: Vec<String>,
    pub trust_label: String,
    pub summary_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortfolioParams {
    pub principal_id: Option<String>,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkRelation {
    pub source_work_uid: String,
    pub target_work_uid: String,
    pub relation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubPmSummary {
    pub work_uid: String,
    pub lifecycle: WireState<WorkLifecycle>,
    pub output_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubPmTree {
    pub work_uid: String,
    pub children: Vec<SubPmSummary>,
}

wire_enum!(CompileStrategy { C1 => "C1", C2ReFold => "C2_ReFold", C3Sch => "C3_SCH" });
wire_enum!(CompileItemState { Fresh => "Fresh", Patched => "Patched", Suppressed => "Suppressed", Failed => "Failed", Unknown => "Unknown" });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConcordCounts {
    pub fresh: u32,
    pub patched: u32,
    pub suppressed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidationCounts {
    pub checked: u32,
    pub invalidated: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileItem {
    pub id: String,
    pub state: WireState<CompileItemState>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileReport {
    pub work_uid: String,
    pub run_id: String,
    pub strategy: WireState<CompileStrategy>,
    pub cached_input_tokens: u64,
    pub uncached_input_tokens: u64,
    pub thinking_reserve: u64,
    pub concord: ConcordCounts,
    pub invalidation_counts: InvalidationCounts,
    pub items: Vec<CompileItem>,
    pub attestation_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnWorkRef {
    pub work_uid: String,
    pub evidence_staleness: Vec<EvidenceHandle>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnView {
    pub work: ReturnWorkRef,
    pub objective: String,
    pub acceptance: Vec<AcceptanceSnapshot>,
    pub last_decision: Option<DecisionRecord>,
    pub unseen_receipts: Vec<Receipt>,
    pub stale_facts: Vec<FactVersion>,
    pub generated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffPacket {
    pub state: String,
    pub severity: WireState<FindingSeverity>,
    pub summary: String,
    pub completed: Vec<String>,
    pub outstanding: Vec<String>,
    pub risks: Vec<String>,
    pub unknowns: Vec<String>,
    pub next_steps: Vec<String>,
    pub evidence: Vec<EvidenceHandle>,
    pub assumptions: Vec<String>,
    pub do_nothing: Option<String>,
    pub source_version: String,
}

wire_enum!(DetailKind {
    ReturnView => "return_view",
    Handoff => "handoff",
    Approval => "approval",
    Evidence => "evidence",
    PlanDiff => "plan_diff",
    Fact => "fact",
    Budget => "budget",
    CompileReport => "compile_report",
    Audit => "audit",
    Receipt => "receipt",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailReadParams {
    pub kind: DetailKind,
    pub id: String,
    pub view: Option<PreviewRequest>,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum DetailView {
    ReturnView(Box<ReturnView>),
    Handoff(Box<HandoffPacket>),
    Approval(Box<ApprovalRequest>),
    Evidence(EvidencePreview),
    PlanDiff(PlanDiff),
    Fact(FactVersion),
    Budget(BudgetSnapshot),
    CompileReport(CompileReport),
    Audit(Value),
    Receipt(Receipt),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetailRead {
    pub view: DetailView,
    pub as_of_seq: u64,
    pub source_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InboxListResponse {
    Page(InboxList),
    NotModified(NotModified),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InboxCountsResponse {
    Counts(InboxListCounts),
    NotModified(NotModified),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DetailReadResponse {
    Detail(Box<DetailRead>),
    NotModified(NotModified),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHeader {
    pub session_id: String,
    pub name: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReadParams {
    pub session_id: String,
    #[serde(flatten)]
    pub page: ReadParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMessage {
    pub entry_id: String,
    pub timestamp_ms: u64,
    pub message: Value,
}

pub type WorkHeaderResponse = ReadResult<WorkHeader>;
pub type PlanFrontierResponse = ReadResult<PlanFrontier>;
pub type PlanDiffResponse = ReadResult<PlanDiff>;
pub type ReceiptsListResponse = ReadPageResult<Receipt>;
pub type ReceiptResponse = ReadResult<Receipt>;
pub type EvidencePreviewResponse = ReadResult<EvidencePreview>;
pub type AcceptanceResponse = ReadResult<AcceptanceSnapshot>;
pub type DecisionsListResponse = ReadPageResult<DecisionRecord>;
pub type FactsListResponse = ReadPageResult<FactVersion>;
pub type BudgetResponse = ReadResult<BudgetSnapshot>;
pub type CompileReportResponse = ReadResult<CompileReport>;
pub type SubPmTreeResponse = ReadResult<SubPmTree>;
pub type HandoffResponse = ReadResult<HandoffPacket>;
pub type ReturnViewResponse = ReadResult<ReturnView>;
pub type MemoryCandidatesResponse = ReadPageResult<MemoryCandidate>;
pub type PortfolioResponse = ReadPageResult<WorkRelation>;
pub type SessionsListResponse = ReadPageResult<SessionHeader>;
pub type SessionGetResponse = ReadResult<SessionHeader>;
pub type SessionMessagesResponse = ReadPageResult<SessionMessage>;
