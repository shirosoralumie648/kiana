//! Persistent engineering file mutation provenance and attribution ledger.
//!
//! Implements Kiana Radiance SPEC §7.2 & §13.3:
//! - Append-only JSONL [`FileProvenanceLedger`] serialized via `kiana-json` with atomic
//!   compaction, bounded retention, and strict Ephemeral zero-disk compliance.
//! - Host-issued execution identity capture for structured file tools (`read`, `write`,
//!   `write_file`, `create_file`, `edit`, `multi_edit`, `multiedit`, `str_replace`,
//!   `delete_file`, `notebook_edit`, `apply_patch`), black-box tools (`bash`, `powershell`,
//!   `mcp__*`, `codemode`), isolated worktree/clone deltas, and external editor edits.
//! - Honesty invariants: concurrent shared-workspace writes with >= 2 mutating actors are
//!   explicitly marked [`AttributionSource::UnknownConcurrent`] with `agent_id: None`, and
//!   unproven blame queries return [`BlameStatus::Unknown`] rather than guessing from
//!   timestamp proximity.

mod diff;
mod ledger;
mod model;
mod tracker;

pub use diff::{
    DiffFileHunks, StructuredToolTarget, compute_line_diff_hunks, extract_mutated_paths_from_args,
    extract_structured_tool_targets, is_black_box_mutating_tool, is_structured_file_tool,
    parse_apply_patch_hunks, parse_git_diff_hunks, parse_hunk_header, parse_unified_hunks,
};
pub use ledger::{
    FileProvenanceLedger, default_continuity_provenance_path, is_ephemeral_env,
    normalize_workspace_relative,
};
pub use model::{
    AttributionSource, BlameStatus, DEFAULT_PROVENANCE_MAX_BYTES, DEFAULT_PROVENANCE_MAX_RECORDS,
    DEFAULT_PROVENANCE_RETENTION_MS, FileChangeKind, FileProvenanceRecord, KianaBlameEntry,
    KianaBlameQuery, ProvenanceContext, ProvenanceError, ProvenanceHunk, ProvenanceOptions,
    ProvenanceRelationSource,
};
pub(crate) use tracker::ToolCapture;
pub use tracker::{
    MutationDetails, SharedMutationGuard, SnapshotDelta, SnapshotFileEntry, WorkspaceFileSnapshot,
    WorkspaceProvenanceTracker, global_tracker, query_workspace_blame, read_workspace_provenance,
};
