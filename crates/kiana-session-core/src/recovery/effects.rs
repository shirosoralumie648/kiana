use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{EvidenceLocator, json_string};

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct McpEffectHints {
    pub read_only: bool,
    pub idempotent: bool,
}

#[derive(Debug, Clone, Default)]
pub struct EffectRegistry {
    registered: BTreeMap<String, EffectClass>,
}

impl EffectRegistry {
    pub fn register(&mut self, tool: String, effect: EffectClass) {
        self.registered.insert(tool, effect);
    }

    pub fn classify_builtin(&self, tool: &str) -> EffectClass {
        match tool {
            "read" | "grep" | "ls" | "find" => EffectClass::PureRead,
            "edit" => EffectClass::Compensable,
            "write" => EffectClass::IdempotentWrite,
            "bash" | "network" | "web_fetch" | "web_search" => EffectClass::UnsafeToRetry,
            _ => self.classify_extension(tool),
        }
    }

    pub fn classify_extension(&self, tool: &str) -> EffectClass {
        self.registered.get(tool).copied().unwrap_or_default()
    }

    pub fn classify_mcp(&self, qualified_tool: &str, _hints: McpEffectHints) -> EffectClass {
        self.classify_extension(qualified_tool)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ExecutionKey {
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,
    pub tool_call_id: String,
    pub args_digest: String,
}

impl ExecutionKey {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectStatus {
    Succeeded,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    ProcessLostAfterDispatch,
    NetworkPartition,
    ResultWriteFailed,
    UnrecordedResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub status: EffectStatus,
    pub output_digest: Option<String>,
    pub result_ref: Option<String>,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionFact {
    pub key: ExecutionKey,
    pub approval_id: Option<String>,
    pub phase: ExecutionPhase,
    pub evidence: EvidenceLocator,
}

impl ExecutionFact {
    pub fn to_json_string(&self) -> String {
        json_string(self)
    }
}
