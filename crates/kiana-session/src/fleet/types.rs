use std::path::PathBuf;

use kiana_policy::PermissionMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::role_charter::{RoleCharter, RoleCharterAuthority};
use crate::subagent::IsolationMode;

use super::registry::RoleHarness;

pub type AgentId = uuid::Uuid;

/// Host-authorized ceiling. The executor inherits the originating session's hooks.
#[derive(Debug, Clone)]
pub struct FleetAuthority {
    pub issuer: String,
    pub model: String,
    pub thinking: String,
    pub rules: RoleCharterAuthority,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentPatch {
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub max_budget_usd: Option<f64>,
    pub write_scope: Option<Vec<String>>,
    pub additional_constraints: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnRequest {
    #[serde(default, with = "uuid_wire::optional")]
    pub parent_id: Option<AgentId>,
    pub role: String,
    pub task: String,
    pub overrides: AgentPatch,
    pub isolation: Option<IsolationMode>,
    pub charter: Option<RoleCharter>,
}

impl SpawnRequest {
    pub fn new(role: impl Into<String>, task: impl Into<String>) -> Self {
        Self {
            parent_id: None,
            role: role.into(),
            task: task.into(),
            overrides: AgentPatch::default(),
            isolation: None,
            charter: None,
        }
    }
}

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
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::HandedOff
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentSnapshot {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecCell {
    pub tool: String,
    pub summary: String,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FleetRead {
    pub receipt: Option<FleetReceipt>,
    pub latest_exec: Option<ExecCell>,
    pub thinking_card: Option<String>,
    pub diff_summary: Option<String>,
    pub output: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAnchor {
    pub path: String,
    pub line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Send,
    Steer,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetAuditEvent {
    #[serde(with = "uuid_wire")]
    pub agent_id: AgentId,
    pub agent_revision: u64,
    pub kind: AuditKind,
    pub message: Option<FleetMessage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOutcome {
    Applied(u64),
    NeedsApproval(uuid::Uuid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelPolicy {
    Retain,
    Cleanup,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffSnapshot {
    #[serde(with = "uuid_wire")]
    pub predecessor: AgentId,
    pub context: FleetRead,
    pub task: String,
    pub worktree_head: Option<String>,
    pub file_versions: std::collections::BTreeMap<String, String>,
}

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

pub(super) mod uuid_wire {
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
