//! The seven canonical cross-client domain projections shared in-process by TUI
//! and over HTTP/WS/SSE by `kiana-server`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::cockpit_projection::{CacheLedgerSnapshot, CacheMissCount, CacheMissReason};
use crate::fleet::AgentStatus;
use crate::subagent::result::ArtifactRef;

use super::identity::{ClientOperatingMode, ExecutionIdentity, RelationSource, to_canonical_json};

// ============================================================================
// 1. ActivityProjection
// ============================================================================

/// Seven-state live runtime pulse surfaced identically in TUI and Desktop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PulseStatus {
    #[default]
    Idle,
    Thinking,
    Executing,
    WaitingApproval,
    Paused,
    Degraded,
    Error,
}

/// Folded execution cell summary in [`ActivityProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ActivityExecCell {
    pub cell_id: String,
    pub tool: String,
    pub category: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub elapsed_ms: u64,
    pub identity: ExecutionIdentity,
}

/// Active Fleet worker pill surfaced in [`ActivityProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct WorkerPill {
    pub agent_id: String,
    pub role: String,
    pub status: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool: Option<String>,
    pub elapsed_ms: u64,
}

/// Projection #1: Live mode, 7-state pulse, active Goal/Phase, folded ExecCells,
/// pending approvals, active workers, and budget counters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ActivityProjection {
    pub identity: ExecutionIdentity,
    pub mode: ClientOperatingMode,
    pub prompt_mode: String,
    pub pulse: PulseStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_work_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_phase: Option<String>,
    #[serde(default)]
    pub exec_cells: Vec<ActivityExecCell>,
    pub pending_approvals: u32,
    #[serde(default)]
    pub active_workers: Vec<WorkerPill>,
    pub tokens_used: u64,
    pub cache_hit_ratio: f64,
    pub cost_usd: f64,
    pub elapsed_ms: u64,
    pub workspace_revision: u64,
    pub incomplete: bool,
}

impl ActivityProjection {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}

// ============================================================================
// 2. ChangesProjection
// ============================================================================

/// Dirty worktree change classification for a file in [`ChangesProjection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
}

/// Footprint touch state recorded by the runtime for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileTouchKind {
    Read,
    Modified,
    Conflict,
    Verified,
}

/// Line-range hunk attributed to a worker, step, or decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AttributedHunk {
    pub start_line: u64,
    pub end_line: u64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_id: Option<String>,
}

/// One changed or touched file entry in [`ChangesProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ChangedFileEntry {
    pub path: String,
    pub change_kind: FileChangeKind,
    pub added_lines: u64,
    pub removed_lines: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch: Option<FileTouchKind>,
    #[serde(default)]
    pub hunks: Vec<AttributedHunk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    pub stale: bool,
}

/// Projection #2: Workspace dirty diff files, touch footprints, hunk attribution,
/// and current workspace revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ChangesProjection {
    pub identity: ExecutionIdentity,
    pub workspace_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_revision: Option<String>,
    pub dirty: bool,
    #[serde(default)]
    pub files: Vec<ChangedFileEntry>,
    pub total_added: u64,
    pub total_removed: u64,
}

impl ChangesProjection {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}

// ============================================================================
// 3. RelationsProjection
// ============================================================================

/// Entity category for nodes in [`RelationsProjection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationNodeKind {
    File,
    Symbol,
    Decision,
    Receipt,
    Evidence,
    Work,
    Task,
    WorkflowNode,
}

/// Stable node reference inside [`RelationsProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RelationNodeRef {
    pub kind: RelationNodeKind,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

/// Renderable node metadata in [`RelationsProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RelationNode {
    pub node: RelationNodeRef,
    pub label: String,
    pub stale: bool,
}

/// Typed relation edge kind spanning code structure, runtime touches, decisions, and verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    Reads,
    Modifies,
    Verifies,
    Decides,
    References,
    Blocks,
    DependsOn,
    ContainsSymbol,
    Imports,
    Calls,
}

/// Attributed edge in [`RelationsProjection`]; every edge carries an explicit [`RelationSource`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RelationEdge {
    pub id: String,
    pub from: RelationNodeRef,
    pub to: RelationNodeRef,
    pub kind: RelationKind,
    pub source: RelationSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_workspace_revision: Option<u64>,
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_ref: Option<ArtifactRef>,
}

/// Projection #3: Typed graph of files, symbols, decisions, receipts, and Work entities
/// with mandatory [`RelationSource`] provenance and staleness tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RelationsProjection {
    pub identity: ExecutionIdentity,
    pub workspace_revision: u64,
    #[serde(default)]
    pub nodes: Vec<RelationNode>,
    #[serde(default)]
    pub edges: Vec<RelationEdge>,
    pub incomplete: bool,
}

impl RelationsProjection {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}

// ============================================================================
// 4. FleetProjection
// ============================================================================

/// Recursive Fleet agent view inside [`FleetProjection`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FleetAgentView {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub role: String,
    pub model: String,
    pub effective_thinking: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<PathBuf>,
    pub status: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool: Option<String>,
    pub elapsed_ms: u64,
    pub tokens: u64,
    pub cost_usd: f64,
    pub needs_approval: bool,
    pub agent_revision: u64,
    #[serde(default)]
    pub children: Vec<Self>,
}

/// Shared task board entry inside [`FleetProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FleetTaskView {
    pub id: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub completed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub write_scope: Vec<String>,
}

/// Workflow run summary inside [`FleetProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct WorkflowRunSummary {
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_uid: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    pub graph_revision: u64,
}

/// Projection #4: Active/queued/completed Fleet agents, shared task board, workflow runs,
/// budget stats, and honest Sub-PM capability indicator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FleetProjection {
    pub identity: ExecutionIdentity,
    #[serde(default)]
    pub agents: Vec<FleetAgentView>,
    #[serde(default)]
    pub tasks: Vec<FleetTaskView>,
    #[serde(default)]
    pub workflow_runs: Vec<WorkflowRunSummary>,
    pub total_tokens: u64,
    pub total_cost_usd: f64,
    pub active_count: usize,
    /// True only for a personal PM session with a durable owner.
    pub sub_pm_supported: bool,
    /// The most recent package lead session IDs for this Work, newest first.
    #[serde(default)]
    pub sub_pm_children: Vec<String>,
}

impl FleetProjection {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}

mod background;
pub use background::*;
mod context;
pub use context::*;
// ============================================================================
// 6. AcceptanceProjection
// ============================================================================

/// Structured `must_not` clause projected from `GoalContract`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GoalMustNotClause {
    pub clause_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub intent_revision: u64,
    pub retired: bool,
}

/// Layer 1 of [`AcceptanceProjection`]: latest Run execution outcome (`Submitted != Accepted`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AcceptanceRunLayer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
}

/// Layer 2 of [`AcceptanceProjection`]: signed & artifact-backed tool receipts summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AcceptanceReceiptLayer {
    pub total_receipts: usize,
    pub signed_receipts: usize,
    pub artifact_backed_receipts: usize,
    pub stale_receipts: usize,
}

/// Spec/test conflict reference surfaced in Layer 3 of [`AcceptanceProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpecTestConflictView {
    pub clause_id: String,
    pub test_id: String,
    pub intent_revision: u64,
    pub repro_evidence_id: String,
}

/// Layer 3 of [`AcceptanceProjection`]: independent verification verdict & staleness check.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AcceptanceVerificationLayer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    pub verified_count: usize,
    pub mismatch_count: usize,
    pub unverifiable_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<String>,
    pub stale: bool,
    #[serde(default)]
    pub spec_test_conflicts: Vec<SpecTestConflictView>,
    #[serde(default)]
    pub reasons: Vec<String>,
}

/// Layer 4 of [`AcceptanceProjection`]: settlement decision and allowed actions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AcceptanceSettlementLayer {
    pub settled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_reason: Option<String>,
    #[serde(default)]
    pub allowed_actions: Vec<String>,
}

/// One evidence row inside [`AcceptanceProjection`], with optional [`ArtifactRef`] pointers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AcceptanceEvidenceRow {
    pub seq: u64,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    pub status: String,
    pub signed: bool,
    pub args_sha256: String,
    pub output_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_artifact: Option<ArtifactRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_artifact: Option<ArtifactRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub stale: bool,
}

/// Projection #6: Strict 4-layer Acceptance view (`Run` / `Receipt` / `Verification` /
/// `Settlement`), structured `GoalContract` clauses, and artifact-backed evidence rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AcceptanceProjection {
    pub identity: ExecutionIdentity,
    pub work_uid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<i64>,
    pub lifecycle: String,
    pub objective: String,
    pub intent_revision: u64,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub must_not: Vec<GoalMustNotClause>,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    pub run_layer: AcceptanceRunLayer,
    pub receipt_layer: AcceptanceReceiptLayer,
    pub verification_layer: AcceptanceVerificationLayer,
    pub settlement_layer: AcceptanceSettlementLayer,
    #[serde(default)]
    pub evidence_rows: Vec<AcceptanceEvidenceRow>,
}

impl AcceptanceProjection {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}

// ============================================================================
// 7. TimelineProjection
// ============================================================================

/// Kind of entry in [`TimelineProjection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineEntryKind {
    UserTurn,
    AssistantTurn,
    ToolCall,
    Decision,
    Approval,
    Verification,
    Compaction,
    WorkFocus,
    Steering,
    System,
}

/// Evidence reference attached to a timeline item with live staleness evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TimelineEvidenceLink {
    pub evidence_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_uri: Option<String>,
    pub source: RelationSource,
    pub stale: bool,
}

/// Ordered entry inside [`TimelineProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TimelineEntryView {
    pub id: String,
    pub kind: TimelineEntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub identity: ExecutionIdentity,
    #[serde(default)]
    pub evidence_refs: Vec<TimelineEvidenceLink>,
    pub steerable: bool,
}

/// Projection #7: Ordered unified stream of turns, tool calls, decisions, approvals,
/// verifications, and steering overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TimelineProjection {
    pub identity: ExecutionIdentity,
    pub workspace_revision: u64,
    #[serde(default)]
    pub entries: Vec<TimelineEntryView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    pub incomplete: bool,
}

impl TimelineProjection {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}
