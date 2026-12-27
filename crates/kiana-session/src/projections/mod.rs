//! Shared cross-client domain projections (Activity, Changes, Relations, Fleet,
//! Context, Acceptance, Timeline) and host-issued [`ExecutionIdentity`].
//!
//! All projection DTOs serialize deterministically via `kiana-json` and are reusable
//! both in-process by the interactive TUI and over HTTP/WS/SSE by `kiana-server`.

mod builders;
mod identity;
mod types;

pub use crate::subagent::result::ArtifactRef;
pub use builders::{
    BackgroundObservation, build_background_projection, build_context_projection,
    build_fleet_projection,
};
pub use identity::{
    ClientOperatingMode, EventDurability, ExecutionIdentity, ProjectionEnvelope, RelationSource,
    to_canonical_json,
};
pub use types::{
    AcceptanceEvidenceRow, AcceptanceProjection, AcceptanceReceiptLayer, AcceptanceRunLayer,
    AcceptanceSettlementLayer, AcceptanceVerificationLayer, ActivityExecCell, ActivityProjection,
    AttributedHunk, BackgroundKnowledge, BackgroundProjection, BackgroundWorkItem, CacheLedgerView,
    CacheMissCountView, ChangedFileEntry, ChangesProjection, ContextBucketView, ContextItemView,
    ContextProjection, FileChangeKind, FileTouchKind, FleetAgentView, FleetProjection,
    FleetTaskView, GoalMustNotClause, PulseStatus, RelationEdge, RelationKind, RelationNode,
    RelationNodeKind, RelationNodeRef, RelationsProjection, SpecTestConflictView,
    SystemPromptLayerView, TimelineEntryKind, TimelineEntryView, TimelineEvidenceLink,
    TimelineProjection, WorkerPill, WorkflowRunSummary,
};
