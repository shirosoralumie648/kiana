//! Stream events for condensation, subagents, and Work lifecycle changes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::ErrorInfo;

/// Operation whose summarization is being retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SummarizationRetrySource {
    /// Summary of a session branch.
    BranchSummary,
    /// Compaction of the session context.
    Compaction,
}

/// Stage of manual context compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CondensationPhase {
    /// Compaction is pending.
    Started,
    /// The reduced context token count has stabilized.
    Settled,
    /// Compaction failed or timed out.
    Failed,
}

/// Progress measurement for manual context compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CondensationEvent {
    /// Current compaction stage.
    pub phase: CondensationPhase,
    /// Token count before compaction.
    pub before_tokens: u64,
    /// Most recently measured token count.
    pub after_tokens: u64,
    /// Number of tokens saved by compaction.
    pub saved_tokens: u64,
    /// Time since compaction began, in milliseconds.
    pub elapsed_ms: u64,
    /// Explanation of the failure, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Subagent lifecycle payload identified by the `kind` field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SubagentEventKind {
    /// The subagent run started.
    Started {
        /// Identifier of the agent assigned to the run.
        agent_id: String,
    },
    /// The subagent run reported progress.
    Progress {
        /// Milliseconds elapsed since the subagent run started.
        elapsed_ms: u64,
        /// Progress message from the subagent.
        message: String,
    },
    /// The subagent run finished.
    Finished {
        /// Total run time in milliseconds.
        elapsed_ms: u64,
    },
    /// The subagent run failed.
    Error {
        /// Structured error for the failed run.
        error: ErrorInfo,
    },
}

/// Work lifecycle envelope shared with the existing Work JSONL projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkEvent {
    /// Version of the Work event protocol.
    pub protocol: u32,
    /// One-based sequence number in the Work event stream.
    pub seq: u64,
    /// Work event timestamp in milliseconds.
    pub at_ms: u64,
    /// Identifier of the Work associated with the event.
    pub work_id: u64,
    /// Identifier of the Work run associated with the event, when applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Identifier of the plan associated with the event, when applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    /// 事件的种类及其载荷；以 `kind` 字段扁平展开到 Work 事件 JSON 中。
    #[serde(flatten)]
    pub kind: WorkEventKind,
}

/// Lifecycle changes for a Work reported on the headless event stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkEventKind {
    /// The Work was created.
    Created,
    /// Execution of the Work started.
    Started {
        /// Execution profile selected for the Work.
        profile: String,
    },
    /// The Work's acceptance criteria were evaluated.
    AcceptanceEvaluated {
        /// Status reported by the acceptance evaluation.
        status: String,
    },
    /// The Work reached a terminal state.
    Terminal {
        /// Final status of the Work.
        status: String,
    },
}
