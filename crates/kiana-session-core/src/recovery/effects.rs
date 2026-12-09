//! Classifies tool effects and records their execution outcomes for recovery.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{EvidenceLocator, json_string};

/// Tool effect classification used to decide whether retrying can reproduce side effects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectClass {
    PureRead,
    IdempotentWrite,
    Compensable,
    UnsafeToRetry,
    #[default]
    Unknown,
}

impl EffectClass {
    /// Reports whether this effect class permits automatic retry.
    pub fn is_safe_to_auto_retry(self) -> bool {
        self == Self::PureRead
    }

    /// The caller must verify the precondition and reuse the original key at dispatch.
    pub fn is_safe_to_auto_retry_with(
        self,
        precondition: Option<&str>,
        key: &ExecutionKey,
    ) -> bool {
        self.is_safe_to_auto_retry()
            || (self == Self::IdempotentWrite
                && precondition.is_some_and(|digest| !digest.is_empty())
                && key.is_complete())
    }
}

/// Untrusted effect metadata advertised by an MCP tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct McpEffectHints {
    pub read_only: bool,
    pub idempotent: bool,
}

/// Registered tool effect classes and fallbacks used during recovery.
#[derive(Debug, Clone, Default)]
pub struct EffectRegistry {
    registered: BTreeMap<String, EffectClass>,
}

impl EffectRegistry {
    /// Registers an explicit effect classification for the named tool.
    pub fn register(&mut self, tool: String, effect: EffectClass) {
        self.registered.insert(tool, effect);
    }

    /// Uses known built-in effects before falling back to the registered classification.
    pub fn classify_builtin(&self, tool: &str) -> EffectClass {
        match tool {
            "read" | "grep" | "ls" | "find" => EffectClass::PureRead,
            "edit" => EffectClass::Compensable,
            "write" => EffectClass::IdempotentWrite,
            "bash" | "network" | "web_fetch" | "web_search" => EffectClass::UnsafeToRetry,
            _ => self.classify_extension(tool),
        }
    }

    /// Returns the effect classification for an extension tool.
    pub fn classify_extension(&self, tool: &str) -> EffectClass {
        self.registered.get(tool).copied().unwrap_or_default()
    }

    /// Classifies the qualified MCP tool using local policy; remote hints cannot grant retry safety.
    pub fn classify_mcp(&self, qualified_tool: &str, _hints: McpEffectHints) -> EffectClass {
        self.classify_extension(qualified_tool)
    }
}

/// Identifies a tool execution across persisted run and recovery records.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ExecutionKey {
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,
    pub tool_call_id: String,
    pub args_digest: String,
}

impl ExecutionKey {
    /// Reports whether the execution key contains all required identifiers.
    pub fn is_complete(&self) -> bool {
        [
            &self.work_uid,
            &self.work_id,
            &self.run_id,
            &self.tool_call_id,
            &self.args_digest,
        ]
        .into_iter()
        .all(|field| !field.is_empty())
    }
}

/// What is known about a tool execution's side effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectStatus {
    Succeeded,
    Failed,
    Unknown,
}

/// Why recovery cannot establish whether a tool effect occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    ProcessLostAfterDispatch,
    NetworkPartition,
    ResultWriteFailed,
    UnrecordedResult,
}

/// Outcome and evidence of a recorded tool execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub status: EffectStatus,
    pub output_digest: Option<String>,
    pub result_ref: Option<String>,
}

/// Persisted phase of an execution tracked by the recovery ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "phase")]
pub enum ExecutionPhase {
    Dispatched {
        effect: EffectClass,
        tool: String,
        resource_scope: String,
    },
    Result {
        result: ExecutionResult,
    },
    OutcomeUnknown {
        reason: UnknownReason,
    },
    DispatchWriteFailed,
}

/// Records an execution identity and phase for recovery reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionFact {
    pub key: ExecutionKey,
    pub approval_id: Option<String>,
    pub phase: ExecutionPhase,
    pub evidence: EvidenceLocator,
}

impl ExecutionFact {
    /// Serializes this execution record for storage or transfer.
    pub fn to_json_string(&self) -> String {
        json_string(self)
    }
}
