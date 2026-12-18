//! Host-issued nullable [`ExecutionIdentity`], durability classification, provenance
//! source tags, and canonical `kiana-json` projection envelope.

use serde::{Deserialize, Serialize};

/// Host-issued identity envelope attached to every durable/volatile event and projection.
///
/// Fields absent in the current execution scope MUST remain `None` (omitted on wire).
/// Clients and runtime helpers MUST NEVER fabricate placeholder Work, Run, Agent, or Task IDs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExecutionIdentity {
    /// Workspace / Space identifier issued by daemon or local host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    /// Active session identifier issued by `SessionManager`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Active branch / leaf identifier within `SessionManager`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
    /// Active focused Work UID (present only in Work mode or Work-scoped runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_uid: Option<String>,
    /// Execution run identifier issued by `WorkEngine` / `AgentSession`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Single turn identifier within a session or run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// Host-issued agent/worker identifier (root agent or Fleet child).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Fleet task board task identifier when scoped to a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// Workflow graph node identifier when scoped to a workflow step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_node_id: Option<String>,
    /// Tool invocation identifier from the model/dispatcher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Parent tool invocation ID when nested inside subagent/workflow execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_tool_call_id: Option<String>,
    /// Host-issued event identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// Host-issued checkpoint identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_id: Option<String>,
    /// Host-issued evidence identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_id: Option<String>,
    /// Monotonic host event sequence number within the stream/session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// Work/plan epoch for optimistic concurrency & staleness checks (`None` outside Work).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u64>,
}

impl ExecutionIdentity {
    /// Creates an empty identity envelope with all fields `None`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts an identity envelope bound to a host-issued session ID (blank strings are ignored).
    pub fn for_session(session_id: impl Into<String>) -> Self {
        Self::new().with_session_id(session_id)
    }

    /// Returns `true` if no identity field has been populated.
    pub fn is_empty(&self) -> bool {
        self.space_id.is_none()
            && self.session_id.is_none()
            && self.branch_id.is_none()
            && self.work_uid.is_none()
            && self.run_id.is_none()
            && self.turn_id.is_none()
            && self.agent_id.is_none()
            && self.task_id.is_none()
            && self.workflow_node_id.is_none()
            && self.tool_call_id.is_none()
            && self.parent_tool_call_id.is_none()
            && self.event_id.is_none()
            && self.checkpoint_id.is_none()
            && self.evidence_id.is_none()
            && self.seq.is_none()
            && self.epoch.is_none()
    }

    pub fn with_space_id(mut self, value: impl Into<String>) -> Self {
        self.space_id = non_empty(value.into());
        self
    }

    pub fn with_session_id(mut self, value: impl Into<String>) -> Self {
        self.session_id = non_empty(value.into());
        self
    }

    pub fn with_branch_id(mut self, value: impl Into<String>) -> Self {
        self.branch_id = non_empty(value.into());
        self
    }

    pub fn with_work_uid(mut self, value: impl Into<String>) -> Self {
        self.work_uid = non_empty(value.into());
        self
    }

    pub fn with_run_id(mut self, value: impl Into<String>) -> Self {
        self.run_id = non_empty(value.into());
        self
    }

    pub fn with_turn_id(mut self, value: impl Into<String>) -> Self {
        self.turn_id = non_empty(value.into());
        self
    }

    pub fn with_agent_id(mut self, value: impl Into<String>) -> Self {
        self.agent_id = non_empty(value.into());
        self
    }

    pub fn with_task_id(mut self, value: impl Into<String>) -> Self {
        self.task_id = non_empty(value.into());
        self
    }

    pub fn with_workflow_node_id(mut self, value: impl Into<String>) -> Self {
        self.workflow_node_id = non_empty(value.into());
        self
    }

    pub fn with_tool_call_id(mut self, value: impl Into<String>) -> Self {
        self.tool_call_id = non_empty(value.into());
        self
    }

    pub fn with_parent_tool_call_id(mut self, value: impl Into<String>) -> Self {
        self.parent_tool_call_id = non_empty(value.into());
        self
    }

    pub fn with_event_id(mut self, value: impl Into<String>) -> Self {
        self.event_id = non_empty(value.into());
        self
    }

    pub fn with_checkpoint_id(mut self, value: impl Into<String>) -> Self {
        self.checkpoint_id = non_empty(value.into());
        self
    }

    pub fn with_evidence_id(mut self, value: impl Into<String>) -> Self {
        self.evidence_id = non_empty(value.into());
        self
    }

    pub fn with_seq(mut self, seq: u64) -> Self {
        self.seq = Some(seq);
        self
    }

    pub fn with_epoch(mut self, epoch: u64) -> Self {
        self.epoch = Some(epoch);
        self
    }

    /// Serializes this identity deterministically through `kiana-json`.
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}

fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Unified durable vs volatile event classification shared across TUI and daemon streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventDurability {
    /// Persisted in SessionManager JSONL / Work Ledger / ArtifactStore; survives restart & replay.
    Durable,
    /// Ephemeral live stream update; never persisted as authoritative state and droppable under backpressure.
    Volatile,
}

/// Dual-mode client operating mode derived strictly from `WorkFocus` + `LegacyChat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientOperatingMode {
    /// Fast single-agent precision mode (`PromptMode::AgentPrecision`).
    Agents,
    /// Governed Work execution mode bound to an active `WorkUid` (`PromptMode::WorkMasterPm`).
    Work,
}

/// Canonical 6-state provenance classification for any edge in `RelationsProjection`
/// or evidence reference. Unattributed edges are forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationSource {
    /// Recorded authoritatively by host runtime / Work ledger / signed receipt.
    Recorded,
    /// Extracted deterministically by `kiana-lsp` or AST/symbol index.
    StaticAnalysis,
    /// Observed directly during live tool execution, file touch, or test run.
    RuntimeObserved,
    /// Heuristic or LLM-inferred link; UI MUST render an explicit `Inferred` badge.
    Inferred,
    /// Explicitly pinned, annotated, or declared by the user.
    UserDeclared,
    /// Legacy or unverified record lacking provenance metadata.
    Unknown,
}

/// Standard wire & in-process projection envelope carrying identity, staleness revision,
/// durability classification, and honesty (`incomplete`) flag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProjectionEnvelope<T> {
    pub identity: ExecutionIdentity,
    pub workspace_revision: u64,
    pub durability: EventDurability,
    /// True if underlying ledger/connection is degraded or reconnecting; UI must show honest banner.
    pub incomplete: bool,
    pub data: T,
}

impl<T: Serialize> ProjectionEnvelope<T> {
    /// Serializes this projection envelope deterministically through `kiana-json`.
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}

/// Serializes any projection DTO deterministically via `kiana-json` (number normalization +
/// canonical JS key ordering and escaping).
pub fn to_canonical_json<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    let wire = serde_json::to_value(value)?;
    let normalized = kiana_json::normalize_numbers(wire);
    Ok(kiana_json::stringify(&normalized))
}
