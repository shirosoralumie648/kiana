//! Parameters and projections for v3 partition reads.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::WireState;
use super::commands::{AcceptanceKey, ApprovalRequest};
use super::errors::ErrorCode;
use super::foreground::{AcceptanceView, InboxCounts, ReceiptStatus, WorkLifecycle};

mod pagination;

pub use pagination::{
    CompileReadParams, FactsListParams, MAX_PAGE_LIMIT, MemoryCandidatesParams, NotModified,
    PageMeta, ReadPage, ReadPageResult, ReadParams, ReadResult, ReadView, ReceiptReadParams,
    ReceiptsListParams, WorkReadParams,
};

/// Number of distinct partition projections in the v3 read protocol.
pub const READ_PARTITION_COUNT: usize = 17;
/// Number of v3 methods that read a partition or session view.
pub const READ_METHOD_COUNT: usize = 19;
wire_enum!("Specifies whether a Work constraint is active or has been removed.", MustNotChangeKind {
    Active => "active",
    Tombstone => "tombstone",
});

/// Versioned constraint that scopes acceptable Work changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MustNotChange {
    pub constraint_id: String,
    pub intent_revision: u64,
    pub change: WireState<MustNotChangeKind>,
    pub constraint: Option<String>,
}

/// Objective and constraints bound to a Work's current intent revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalContract {
    pub objective: String,
    pub intent_revision: u64,
    pub must_not: Vec<MustNotChange>,
}

/// Identity, lifecycle, current goal, and revisions for a Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkHeader {
    pub work_uid: String,
    pub revision: u64,
    pub owner_epoch: u64,
    pub contract_hash: String,
    pub lifecycle: WireState<WorkLifecycle>,
    pub reference: String,
    pub goal_contract: GoalContract,
    /// Absent until a route has actually been recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<super::foreground::DynamicRouting>,
}

wire_enum!("Lifecycle state of an individual plan node.", PlanNodeState {
    Pending => "Pending",
    Ready => "Ready",
    Running => "Running",
    Blocked => "Blocked",
    Submitted => "Submitted",
    Complete => "Complete",
    Cancelled => "Cancelled",
});

/// Projected plan node with its execution state and dependencies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanNodeView {
    pub node_id: String,
    pub title: String,
    pub state: WireState<PlanNodeState>,
    pub prerequisites: Vec<String>,
    pub child_work_uid: Option<String>,
}

/// Progress counters belonging to a Work plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressView {
    pub completed: u32,
    pub total: u32,
    pub blocked: u32,
}

/// Plan nodes and progress currently relevant to executing a Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanFrontier {
    pub work_uid: String,
    pub graph_rev: u64,
    pub graph_hash: String,
    pub nodes: Vec<PlanNodeView>,
    pub progress: ProgressView,
}

/// Parameters for reading the plan changes between graph revisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDiffParams {
    pub work_uid: String,
    pub from_revision: u64,
    pub to_revision: u64,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Changes to the Work plan between two graph revisions.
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

/// Recorded domain decision and the context behind it.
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

/// Attestation for Work evidence, with its status and retained handles.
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

wire_enum!("Availability and verification state of an evidence reference.", EvidenceStatus {
    Available => "Available",
    Moved => "Moved",
    Stale => "Stale",
    Missing => "Missing",
});

wire_enum!("Evaluation result reported for evidence.", EvidenceVerdict {
    Verified => "Verified",
    Failed => "Failed",
    Unverifiable => "Unverifiable",
});

/// Reference to an evidence artifact and its validation metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceHandle {
    pub evidence_id: String,
    pub status: WireState<EvidenceStatus>,
    pub observed_version: String,
    pub source_version: String,
    pub verdict: WireState<EvidenceVerdict>,
}

/// Kind and bounds of a requested evidence preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewRequest {
    Text { max_bytes: u32 },
    Diff { max_bytes: u32 },
    Image { max_dimension: u32 },
    Pdf { max_pages: u32 },
}

impl PreviewRequest {
    /// Checks preview input limits and cursor compatibility.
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

/// Bounded payload returned for an evidence preview.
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

/// Request to preview evidence belonging to a Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidencePreviewParams {
    pub work_uid: String,
    pub evidence_id: String,
    pub view: PreviewRequest,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Preview result with an evidence handle and any returned content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidencePreview {
    pub evidence: EvidenceHandle,
    pub preview: Option<PreviewResponse>,
}

wire_enum!("Lifecycle state of a versioned domain fact.", FactState {
    Current => "Current",
    Historical => "Historical",
    Unknown => "Unknown",
});

/// Tracked fact at a particular revision and state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactVersion {
    pub fact_id: String,
    pub version: u64,
    pub state: WireState<FactState>,
    pub needs_review: bool,
    pub evidence_refs: Vec<String>,
}

wire_enum!("Reason associated with the Work's acceptance state.", AcceptanceReason {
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

wire_enum!("Severity levels for evaluation findings.", FindingSeverity { P0 => "P0", P1 => "P1", P2 => "P2", P3 => "P3" });
wire_enum!("Kind of principal that made an acceptance decision.", AcceptanceDecider {
    Gate => "Gate",
    UserOverride => "UserOverride",
    ManualReconciliation => "ManualReconciliation",
});

/// Evaluation finding associated with Work acceptance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceFinding {
    pub severity: WireState<FindingSeverity>,
    pub message_key: String,
    pub message_args: Vec<String>,
    pub evidence_refs: Vec<String>,
}

/// Current acceptance decision and the findings and evidence that support it.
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

wire_enum!("Category of a Work inbox entry.", InboxKind {
    Approval => "approval",
    Attention => "attention",
    Acceptance => "acceptance",
    Notification => "notification",
});

/// Client-visible item requiring attention or reporting a Work update.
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

/// Parameters for reading inbox entries with optional filters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxReadParams {
    pub kind: Option<InboxKind>,
    pub read: Option<bool>,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Result page of projected inbox entries and summary counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxList {
    pub items: Vec<InboxItem>,
    pub counts: InboxCounts,
    #[serde(flatten)]
    pub meta: PageMeta,
}

/// Inbox totals for the requested scopes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxListCounts {
    pub counts: InboxCounts,
    pub as_of_seq: u64,
    pub etag: String,
}

wire_enum!("Threshold reached by a budget's measured usage.", BudgetThreshold {
    Normal => "normal",
    Half => "half",
    NearLimit => "near_limit",
    Exhausted => "exhausted",
});

/// Usage and limit for a single budget dimension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetNode {
    pub budget_id: String,
    pub used_micro_usd: u64,
    pub limit_micro_usd: Option<u64>,
    pub threshold: WireState<BudgetThreshold>,
    pub children: Vec<BudgetNode>,
}

impl BudgetThreshold {
    /// Determines the budget threshold from current usage and optional limit.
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

/// Current usage and budget limits for the Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetSnapshot {
    pub work_uid: String,
    pub root: BudgetNode,
}

wire_enum!("Review state of a proposed memory item.", MemoryCandidateState {
    Proposed => "Proposed",
    Promoted => "Promoted",
    Discarded => "Discarded",
    Invalidated => "Invalidated",
});

/// A memory observation proposed for promotion or discard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCandidate {
    pub candidate_id: String,
    pub state: WireState<MemoryCandidateState>,
    pub source_refs: Vec<String>,
    pub trust_label: String,
    pub summary_ref: String,
}

/// Read parameters for the collection of Works related to a Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortfolioParams {
    pub principal_id: Option<String>,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Relationship connecting a Work to another Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkRelation {
    pub source_work_uid: String,
    pub target_work_uid: String,
    pub relation: String,
}

/// Projected status and progress for one subordinate project manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubPmSummary {
    pub work_uid: String,
    pub lifecycle: WireState<WorkLifecycle>,
    pub output_ref: Option<String>,
}

/// Subordinate project managers and their relationships within a Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubPmTree {
    pub work_uid: String,
    pub children: Vec<SubPmSummary>,
}

wire_enum!("Context compilation strategy identified on the wire.", CompileStrategy {
    C1 => "C1",
    C2ReFold => "C2_ReFold",
    C3Sch => "C3_SCH",
});
wire_enum!("Freshness and processing state of an item in a context compilation report.", CompileItemState {
    Fresh => "Fresh",
    Patched => "Patched",
    Suppressed => "Suppressed",
    Failed => "Failed",
    Unknown => "Unknown",
});

/// Counts of context compilation items by agreement state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConcordCounts {
    pub fresh: u32,
    pub patched: u32,
    pub suppressed: u32,
}

/// Counters for invalidations observed during compilation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidationCounts {
    pub checked: u32,
    pub invalidated: u32,
}

/// Context compilation item with its current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileItem {
    pub id: String,
    pub state: WireState<CompileItemState>,
    pub reason: Option<String>,
}

/// Context compilation strategy, items, and diagnostic counts for a run.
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

/// Reference to a Work included in a return view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnWorkRef {
    pub work_uid: String,
    pub evidence_staleness: Vec<EvidenceHandle>,
}

/// Context and Work references presented when returning to a session.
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

/// Portable Work handoff projection with its current goal and evidence.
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

wire_enum!("Requested projection for a control-plane detail read.", DetailKind {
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

/// Parameters for reading one structured detail projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailReadParams {
    pub kind: DetailKind,
    pub id: String,
    pub view: Option<PreviewRequest>,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Typed data variants returned by the control-plane detail read.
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

/// Structured detail projection at a specific sequence version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetailRead {
    pub view: DetailView,
    pub as_of_seq: u64,
    pub source_version: String,
}

/// Response to an inbox list read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InboxListResponse {
    Page(InboxList),
    NotModified(NotModified),
}

/// Response to an inbox count read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InboxCountsResponse {
    Counts(InboxListCounts),
    NotModified(NotModified),
}

/// Response to a structured detail read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DetailReadResponse {
    Detail(Box<DetailRead>),
    NotModified(NotModified),
}

/// Summary metadata for a session exposed by a partition read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHeader {
    pub session_id: String,
    pub name: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Read options for a specified session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReadParams {
    pub session_id: String,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Projected message from a session transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMessage {
    pub entry_id: String,
    pub timestamp_ms: u64,
    pub message: Value,
}

/// Conditional read response for a Work header.
pub type WorkHeaderResponse = ReadResult<WorkHeader>;
/// Conditional read response for a Work plan frontier.
pub type PlanFrontierResponse = ReadResult<PlanFrontier>;
/// Conditional read response for a Work plan diff.
pub type PlanDiffResponse = ReadResult<PlanDiff>;
/// Paginated Work receipt response.
pub type ReceiptsListResponse = ReadPageResult<Receipt>;
/// Conditional read response for one receipt.
pub type ReceiptResponse = ReadResult<Receipt>;
/// Conditional read response for one evidence preview.
pub type EvidencePreviewResponse = ReadResult<EvidencePreview>;
/// Conditional read response for the Work acceptance projection.
pub type AcceptanceResponse = ReadResult<AcceptanceSnapshot>;
/// Paginated decision record response.
pub type DecisionsListResponse = ReadPageResult<DecisionRecord>;
/// Paginated fact revision response.
pub type FactsListResponse = ReadPageResult<FactVersion>;
/// Conditional read response for the Work budget projection.
pub type BudgetResponse = ReadResult<BudgetSnapshot>;
/// Conditional read response for a context compilation report.
pub type CompileReportResponse = ReadResult<CompileReport>;
/// Conditional read response for the subordinate project manager tree.
pub type SubPmTreeResponse = ReadResult<SubPmTree>;
/// Conditional read response containing a Work handoff packet.
pub type HandoffResponse = ReadResult<HandoffPacket>;
/// Conditional read response containing a Work return view.
pub type ReturnViewResponse = ReadResult<ReturnView>;
/// Paginated memory candidate response.
pub type MemoryCandidatesResponse = ReadPageResult<MemoryCandidate>;
/// Paginated response for related Works.
pub type PortfolioResponse = ReadPageResult<WorkRelation>;
/// Paginated session header response.
pub type SessionsListResponse = ReadPageResult<SessionHeader>;
/// Conditional read response for one session header.
pub type SessionGetResponse = ReadResult<SessionHeader>;
/// Paginated response for projected session messages.
pub type SessionMessagesResponse = ReadPageResult<SessionMessage>;
