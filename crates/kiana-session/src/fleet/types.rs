//! Fleet request, status, message, and audit types.

use std::path::PathBuf;

use kiana_policy::PermissionMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::role_charter::{RoleCharter, RoleCharterAuthority};
use crate::subagent::IsolationMode;

use super::registry::RoleHarness;

/// Stable identifier for a Fleet agent.
pub type AgentId = uuid::Uuid;

/// Host-authorized ceiling. The executor inherits the originating session's hooks.
#[derive(Debug, Clone)]
pub struct FleetAuthority {
    pub issuer: String,
    pub model: String,
    pub thinking: String,
    pub rules: RoleCharterAuthority,
}

/// Requested changes to a running or prospective agent’s configuration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentPatch {
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub max_budget_usd: Option<f64>,
    pub write_scope: Option<Vec<String>>,
    pub additional_constraints: Vec<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Inputs and requested authority for a Fleet agent launch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnRequest {
    /// Set only by the Work governor. Kept across checkpoints, patch and handoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) work_uid: Option<crate::work_d0::WorkUid>,
    /// Durable marker: restored batch agents must fail closed without host evidence.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) batch_read_required: bool,
    /// In-process only; never accepts evidence supplied by a model or serialized input.
    #[serde(skip)]
    pub(crate) batch_evidence: Option<std::sync::Arc<crate::fleet::batch_read::ReadEvidence>>,
    /// Set by the workflow host and admitted only for the native executor.
    #[serde(skip)]
    pub(crate) workflow_output: Option<WorkflowOutputRetry>,
    #[serde(default, with = "uuid_wire::optional")]
    pub parent_id: Option<AgentId>,
    pub role: String,
    pub task: String,
    pub overrides: AgentPatch,
    pub isolation: Option<IsolationMode>,
    pub charter: Option<RoleCharter>,
}

impl SpawnRequest {
    /// Creates a root launch request with defaults from the chosen role.
    pub fn new(role: impl Into<String>, task: impl Into<String>) -> Self {
        Self {
            parent_id: None,
            work_uid: None,
            batch_read_required: false,
            batch_evidence: None,
            workflow_output: None,
            role: role.into(),
            task: task.into(),
            overrides: AgentPatch::default(),
            isolation: None,
            charter: None,
        }
    }
}

/// Live-only output validation and retry allowance for a single Fleet worker.
#[derive(Debug, Clone)]
pub(crate) struct WorkflowOutputRetry {
    pub(crate) schema: Value,
    pub(crate) remaining: u32,
}

/// Effective role configuration after authority and overrides are applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentConfiguration {
    pub role: String,
    pub model: String,
    pub thinking: String,
    pub harness: RoleHarness,
    pub permission_mode: PermissionMode,
    pub tools: Vec<String>,
    pub write_scope: Vec<String>,
    pub max_budget_usd: Option<f64>,
    pub max_turns: Option<u32>,
    pub max_tokens: Option<u64>,
    pub skills: Vec<String>,
    pub instructions: String,
    pub charter_prompt: Option<String>,
    pub additional_constraints: Vec<String>,
}

/// Execution state of a Fleet agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Queued,
    Running,
    Pausing,
    Paused,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    HandedOff,
}

impl AgentStatus {
    /// Returns whether the agent has finished, failed, been cancelled, or handed off.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::HandedOff
        )
    }
}

/// Observable status, usage, and configuration revision for an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_uid: Option<crate::work_d0::WorkUid>,
    #[serde(with = "uuid_wire")]
    pub agent_id: AgentId,
    #[serde(default, with = "uuid_wire::optional")]
    pub parent_id: Option<AgentId>,
    pub role: String,
    pub model: String,
    pub effective_thinking: String,
    pub worktree: Option<PathBuf>,
    pub status: AgentStatus,
    pub current_tool: Option<String>,
    pub elapsed_ms: u64,
    pub tokens: u64,
    pub cost_usd: f64,
    pub needs_approval: bool,
    pub agent_revision: u64,
}

/// Agent snapshot and nested child agents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentTree {
    #[serde(flatten)]
    pub agent: AgentSnapshot,
    pub children: Vec<Self>,
}

/// User-facing summary. Raw transcripts are kept by the underlying session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetReceipt {
    pub conclusion: String,
    pub evidence_refs: Vec<String>,
    pub version_anchor: Option<String>,
    pub unknowns_and_risks: Vec<String>,
}

/// Summary and exit status of the latest reported tool execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecCell {
    pub tool: String,
    pub summary: String,
    pub exit_code: Option<i32>,
}

/// Selected agent output and receipts exposed through the Fleet read API.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FleetRead {
    pub receipt: Option<FleetReceipt>,
    pub latest_exec: Option<ExecCell>,
    pub thinking_card: Option<String>,
    pub diff_summary: Option<String>,
    #[serde(default, skip_serializing_if = "super::Localization::is_empty")]
    pub localization: super::Localization,
    pub output: Option<Value>,
}

/// Repository path and line attached to a Fleet message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAnchor {
    pub path: String,
    pub line: u32,
}

/// Ordinary message or a request to steer execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Send,
    Steer,
}

/// Directed agent message with optional source anchors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetMessage {
    #[serde(with = "uuid_wire")]
    pub id: uuid::Uuid,
    #[serde(default, with = "uuid_wire::optional")]
    pub from: Option<AgentId>,
    #[serde(with = "uuid_wire")]
    pub to: AgentId,
    pub kind: MessageKind,
    pub text: String,
    pub anchors: Vec<MessageAnchor>,
    pub hop: u8,
}

/// Delivery progress of one Fleet message. `SentWithRequest` only confirms the
/// message was included in a request; it does not mean the model understood or acted on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDeliveryState {
    Queued,
    AgentQueued,
    SentWithRequest,
    ConnectionInterrupted,
    AgentEnded,
    MailboxFull,
}

impl MessageDeliveryState {
    /// Returns whether the message is still waiting for its next request.
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Queued | Self::AgentQueued)
    }
}

/// Explicit reply associated with a message when a completed turn answered it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDeliveryReply {
    pub turn: u32,
    pub excerpt: String,
    pub replied_at_ms: u64,
}

/// Queryable delivery status keyed by the original message id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDeliveryStatus {
    #[serde(with = "uuid_wire")]
    pub message_id: uuid::Uuid,
    #[serde(default, with = "uuid_wire::optional")]
    pub from: Option<AgentId>,
    #[serde(with = "uuid_wire")]
    pub to: AgentId,
    pub kind: MessageKind,
    pub state: MessageDeliveryState,
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_at_ms: Option<u64>,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_queued_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<MessageDeliveryReply>,
}

/// Count and earliest wait of messages that have not been sent with a request yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageWaitSummary {
    #[serde(with = "uuid_wire")]
    pub agent_id: AgentId,
    pub waiting: usize,
    pub queued: usize,
    pub agent_queued: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_queued_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_waiting_ms: Option<u64>,
}

/// Fleet operation recorded in the audit trail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditKind {
    Spawn,
    Send,
    Steer,
    PatchRequested,
    PatchApplied,
    PatchDenied,
    Pause,
    Resume,
    Cancel,
    Handoff,
}

/// Audited operation at a specific agent revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetAuditEvent {
    #[serde(with = "uuid_wire")]
    pub agent_id: AgentId,
    pub agent_revision: u64,
    pub kind: AuditKind,
    pub message: Option<FleetMessage>,
}

/// Live state-transition event emitted by [`super::Fleet`] on mutations and completions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FleetEvent {
    Spawned {
        #[serde(with = "uuid_wire")]
        agent_id: AgentId,
        role: String,
        #[serde(default, with = "uuid_wire::optional")]
        parent_id: Option<AgentId>,
    },
    MessageQueued {
        #[serde(with = "uuid_wire")]
        agent_id: AgentId,
        #[serde(with = "uuid_wire")]
        message_id: uuid::Uuid,
        message_kind: MessageKind,
    },
    MessageDeliveryUpdated {
        #[serde(with = "uuid_wire")]
        agent_id: AgentId,
        #[serde(with = "uuid_wire")]
        message_id: uuid::Uuid,
        message_kind: MessageKind,
        state: MessageDeliveryState,
        waiting: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        oldest_waiting_ms: Option<u64>,
    },
    PatchRequested {
        #[serde(with = "uuid_wire")]
        agent_id: AgentId,
        #[serde(with = "uuid_wire")]
        approval_id: uuid::Uuid,
    },
    PatchResolved {
        #[serde(with = "uuid_wire")]
        agent_id: AgentId,
        approved: bool,
        agent_revision: u64,
    },
    StatusChanged {
        #[serde(with = "uuid_wire")]
        agent_id: AgentId,
        status: AgentStatus,
        agent_revision: u64,
    },
    ProgressUpdated {
        #[serde(with = "uuid_wire")]
        agent_id: AgentId,
        current_tool: Option<String>,
        tokens: u64,
        cost_usd: f64,
        needs_approval: bool,
    },
    HandedOff {
        #[serde(with = "uuid_wire")]
        from_agent_id: AgentId,
        #[serde(with = "uuid_wire")]
        to_agent_id: AgentId,
        role: String,
    },
    Completed {
        #[serde(with = "uuid_wire")]
        agent_id: AgentId,
        status: AgentStatus,
    },
    TaskUpdated {
        task_id: String,
        action: String,
        #[serde(default, with = "uuid_wire::optional")]
        owner: Option<AgentId>,
        completed: bool,
    },
}

/// Applied revision or the approval required for a proposed change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOutcome {
    Applied(u64),
    NeedsApproval(uuid::Uuid),
}

/// Whether cancellation retains or cleans the agent workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelPolicy {
    Retain,
    Cleanup,
}

/// Predecessor task, output, and workspace evidence for a handoff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffSnapshot {
    #[serde(with = "uuid_wire")]
    pub predecessor: AgentId,
    pub context: FleetRead,
    pub task: String,
    pub worktree_head: Option<String>,
    pub file_versions: std::collections::BTreeMap<String, String>,
}

/// Fleet execution, admission, messaging, or persistence failure.
#[derive(Debug, thiserror::Error)]
pub enum FleetError {
    #[error("unknown fleet agent {0}")]
    UnknownAgent(AgentId),
    #[error("unknown fleet role {0:?}")]
    UnknownRole(String),
    #[error("invalid fleet operation: {0}")]
    Invalid(String),
    #[error("fleet permission denied: {0}")]
    Permission(String),
    #[error("fleet mailbox is full")]
    MailboxFull,
    #[error("fleet message hop limit exceeded")]
    HopLimit,
    #[error("fleet executor failed: {0}")]
    Executor(String),
    #[error("fleet durability failed: {0}")]
    Durability(String),
    #[error(transparent)]
    Isolation(#[from] crate::subagent::IsolationError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub(crate) mod uuid_wire {
    use serde::{Deserialize, Deserializer, Serializer};
    use uuid::Uuid;

    pub fn serialize<S: Serializer>(value: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
        parse::<D::Error>(&String::deserialize(deserializer)?)
    }

    fn parse<E: serde::de::Error>(value: &str) -> Result<Uuid, E> {
        Uuid::parse_str(value).map_err(E::custom)
    }

    pub mod optional {
        use super::*;

        pub fn serialize<S: Serializer>(
            value: &Option<Uuid>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(value) => serializer.serialize_some(&value.to_string()),
                None => serializer.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Uuid>, D::Error> {
            Option::<String>::deserialize(deserializer)?
                .as_deref()
                .map(parse::<D::Error>)
                .transpose()
        }
    }
}
