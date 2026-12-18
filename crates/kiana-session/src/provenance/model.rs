//! Canonical types for engineering file provenance and line-level attribution.
//!
//! Matches Kiana Radiance SPEC §7.2 & §13.3 and `TUI_RUNTIME_CONTRACT.md` §3:
//! - Every mutation carries an explicit [`AttributionSource`] and maps to one of the
//!   6 canonical [`ProvenanceRelationSource`] tags.
//! - Ambiguous concurrent writes in a shared workspace MUST use
//!   [`AttributionSource::UnknownConcurrent`] with `agent_id: None`.
//! - Unproven line ranges MUST return explicit [`BlameStatus::Unknown`] rather than
//!   guessing attribution from timestamp proximity.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Default maximum number of provenance records retained per workspace ledger.
pub const DEFAULT_PROVENANCE_MAX_RECORDS: usize = 20_000;
/// Default retention window for provenance records (30 days in milliseconds).
pub const DEFAULT_PROVENANCE_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// Default soft byte cap before append-only JSONL compacts atomically (16 MiB).
pub const DEFAULT_PROVENANCE_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Classification of a file-level touch or mutation in [`FileProvenanceRecord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Read,
    Create,
    Modify,
    Delete,
    Rename,
}

impl FileChangeKind {
    /// Returns `true` when this change mutates workspace state (`Create`, `Modify`, `Delete`, `Rename`).
    pub fn is_mutation(self) -> bool {
        !matches!(self, Self::Read)
    }

    /// Stable lowercase identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Create => "create",
            Self::Modify => "modify",
            Self::Delete => "delete",
            Self::Rename => "rename",
        }
    }
}

/// Host-attested origin of a recorded file mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributionSource {
    /// Observed directly by the host around a structured or black-box tool execution.
    RecordedTool,
    /// Captured from an isolated Git worktree or CoW clone baseline-to-delta diff.
    IsolatedWorktreeDelta,
    /// Observed by the workspace filesystem watcher while no mutating tool was active.
    ExternalEditor,
    /// Shared-workspace mutation while >= 2 concurrent mutating actors were active,
    /// or a filesystem change observed concurrently with active shared-workspace mutation.
    /// `agent_id` MUST remain `None`.
    UnknownConcurrent,
}

impl AttributionSource {
    /// Stable lowercase identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RecordedTool => "recorded_tool",
            Self::IsolatedWorktreeDelta => "isolated_worktree_delta",
            Self::ExternalEditor => "external_editor",
            Self::UnknownConcurrent => "unknown_concurrent",
        }
    }
}

/// Canonical 6-state provenance classification matching `TUI_RUNTIME_CONTRACT.md` §3
/// and `kiana_lsp::relations::RelationSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceRelationSource {
    /// Recorded authoritatively by host runtime, Work ledger, or signed receipt.
    Recorded,
    /// Extracted deterministically by `kiana-lsp` or AST/symbol index.
    StaticAnalysis,
    /// Observed directly during live tool execution, file touch, external edit, or test run.
    RuntimeObserved,
    /// Heuristic or LLM-inferred link; clients MUST surface an explicit `Inferred` badge.
    Inferred,
    /// Explicitly pinned, annotated, or declared by the user.
    UserDeclared,
    /// Ambiguous concurrent write or unproven/unverified record lacking provenance metadata.
    Unknown,
}

impl ProvenanceRelationSource {
    /// All 6 canonical `RelationSource` tags in contract order.
    pub const ALL: [Self; 6] = [
        Self::Recorded,
        Self::StaticAnalysis,
        Self::RuntimeObserved,
        Self::Inferred,
        Self::UserDeclared,
        Self::Unknown,
    ];

    /// Stable snake_case wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::StaticAnalysis => "static_analysis",
            Self::RuntimeObserved => "runtime_observed",
            Self::Inferred => "inferred",
            Self::UserDeclared => "user_declared",
            Self::Unknown => "unknown",
        }
    }
}

/// Line-level diff hunk recorded alongside a [`FileProvenanceRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProvenanceHunk {
    /// 1-based starting line in the pre-change file (`0` when inserting into an empty/new file).
    pub old_start: u32,
    /// Number of lines removed/replaced from the pre-change file.
    pub old_lines: u32,
    /// 1-based starting line in the post-change file (`0` when the file is emptied/deleted).
    pub new_start: u32,
    /// Number of lines present in the post-change file for this hunk.
    pub new_lines: u32,
    /// Optional concise context or hunk summary (never fabricated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl ProvenanceHunk {
    /// Returns the inclusive 1-based `(start_line, end_line)` affected in the post-change file.
    pub fn new_line_range(&self) -> (u32, u32) {
        if self.new_lines > 0 {
            let start = self.new_start.max(1);
            (start, start.saturating_add(self.new_lines - 1))
        } else {
            let anchor = self.new_start.max(1);
            (anchor, anchor)
        }
    }

    /// Returns `true` if this hunk overlaps the inclusive 1-based `[line_start, line_end]` range.
    pub fn overlaps_lines(&self, line_start: u32, line_end: u32) -> bool {
        let lo = line_start.min(line_end).max(1);
        let hi = line_start.max(line_end).max(1);
        let (hunk_lo, hunk_hi) = self.new_line_range();
        hunk_lo <= hi && hunk_hi >= lo
    }
}

/// Host-issued execution identity envelope attached to newly recorded provenance events.
///
/// Fields MUST come from host runtime state (session, work scope, tool dispatcher,
/// isolation ownership) — NEVER from untrusted model tool arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProvenanceContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_id: Option<String>,
}

/// Persistent append-only provenance record for a single workspace file event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FileProvenanceRecord {
    pub event_id: String,
    pub timestamp_ms: u64,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub kind: FileChangeKind,
    pub source: AttributionSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hunks: Vec<ProvenanceHunk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_id: Option<String>,
}

impl FileProvenanceRecord {
    /// Constructs a new provenance record from host-issued [`ProvenanceContext`].
    pub fn from_context(
        path: impl Into<String>,
        kind: FileChangeKind,
        source: AttributionSource,
        context: &ProvenanceContext,
    ) -> Self {
        let mut record = Self {
            event_id: format!("prov_{}", Uuid::new_v4().simple()),
            timestamp_ms: now_millis(),
            path: path.into(),
            old_path: None,
            kind,
            source,
            space_id: context.space_id.clone(),
            session_id: context.session_id.clone(),
            work_uid: context.work_uid.clone(),
            run_id: context.run_id.clone(),
            agent_id: context.agent_id.clone(),
            task_id: context.task_id.clone(),
            workflow_node_id: context.workflow_node_id.clone(),
            tool_name: context.tool_name.clone(),
            tool_call_id: context.tool_call_id.clone(),
            before_sha256: None,
            after_sha256: None,
            hunks: Vec::new(),
            reason_summary: None,
            decision_id: context.decision_id.clone(),
            evidence_id: context.evidence_id.clone(),
            worktree_id: context.worktree_id.clone(),
        };
        record.enforce_honesty_invariants();
        record
    }

    /// Enforces non-negotiable provenance honesty invariants:
    /// - `UnknownConcurrent` MUST NEVER carry a guessed `agent_id`.
    /// - `ExternalEditor` MUST NEVER claim an agent identity.
    pub fn enforce_honesty_invariants(&mut self) {
        if matches!(
            self.source,
            AttributionSource::UnknownConcurrent | AttributionSource::ExternalEditor
        ) {
            self.agent_id = None;
        }
    }

    /// Maps this record to its canonical 6-state [`ProvenanceRelationSource`] tag.
    pub fn relation_source(&self) -> ProvenanceRelationSource {
        match (self.source, self.kind) {
            (AttributionSource::UnknownConcurrent, _) => ProvenanceRelationSource::Unknown,
            (AttributionSource::ExternalEditor, _) => ProvenanceRelationSource::RuntimeObserved,
            (AttributionSource::RecordedTool, FileChangeKind::Read) => {
                ProvenanceRelationSource::RuntimeObserved
            }
            (AttributionSource::RecordedTool, _) => ProvenanceRelationSource::Recorded,
            (AttributionSource::IsolatedWorktreeDelta, _) => ProvenanceRelationSource::Recorded,
        }
    }
}

/// Query parameters for exact host-recorded blame lookup (`KianaBlame`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct KianaBlameQuery {
    /// Workspace-relative POSIX path.
    pub path: String,
    /// Optional 1-based inclusive start line (`None` = whole file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    /// Optional 1-based inclusive end line (`None` = `line_start`, or whole file if both `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    /// Include `FileChangeKind::Read` records (defaults to `false`, mutations only).
    #[serde(default)]
    pub include_reads: bool,
    /// Maximum number of entries to return (newest first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl KianaBlameQuery {
    /// Whole-file mutation blame query.
    pub fn for_path(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            ..Default::default()
        }
    }

    /// Line-range mutation blame query (1-based inclusive).
    pub fn for_lines(path: impl Into<String>, line_start: u32, line_end: u32) -> Self {
        Self {
            path: path.into(),
            line_start: Some(line_start),
            line_end: Some(line_end),
            ..Default::default()
        }
    }
}

/// Honesty status for a [`KianaBlameEntry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlameStatus {
    /// Exact host-recorded provenance matching the queried path and line range.
    Exact,
    /// Host-recorded file-level mutation without line-level hunk proof for a range query.
    FileLevelOnly,
    /// Explicitly unproven, unrecorded, stale against disk, or ambiguous concurrent mutation.
    Unknown,
}

/// One provenance blame entry returned by [`crate::provenance::FileProvenanceLedger::blame`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct KianaBlameEntry {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    pub status: BlameStatus,
    pub relation_source: ProvenanceRelationSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution_source: Option<AttributionSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<FileProvenanceRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_hunks: Vec<ProvenanceHunk>,
    /// `true` when current disk bytes diverge from `record.after_sha256`.
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Retention and size bounds for [`crate::provenance::FileProvenanceLedger`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceOptions {
    /// Maximum number of records kept in memory and persisted on compaction.
    pub max_records: usize,
    /// Maximum age of records in milliseconds (`0` disables age-based eviction).
    pub retention_ms: u64,
    /// Soft byte limit on the JSONL file before triggering atomic compaction.
    pub max_file_bytes: u64,
}

impl Default for ProvenanceOptions {
    fn default() -> Self {
        Self {
            max_records: DEFAULT_PROVENANCE_MAX_RECORDS,
            retention_ms: DEFAULT_PROVENANCE_RETENTION_MS,
            max_file_bytes: DEFAULT_PROVENANCE_MAX_BYTES,
        }
    }
}

/// Errors returned by [`crate::provenance::FileProvenanceLedger`].
#[derive(Debug, thiserror::Error)]
pub enum ProvenanceError {
    #[error("file provenance io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("path `{path}` is outside workspace `{workdir}`")]
    OutsideWorkdir { path: String, workdir: String },
    #[error("failed to serialize provenance record: {0}")]
    Serialize(String),
}

pub(crate) fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
