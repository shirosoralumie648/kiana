use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
    BoxFuture, JsonValue,
};

/// Whole-turn or per-tool execution mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolExecutionMode {
    /// Execute each call by itself, including its post-execution hook.
    Sequential,
    /// Allow shared calls to overlap. On a tool this declares static shared safety.
    Parallel,
}

/// Concurrency safety of one tool call with its actual arguments.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ConcurrencySafety {
    /// May overlap with other shared calls.
    Shared,
    /// Runs by itself once earlier calls settle.
    #[default]
    Exclusive,
}

/// Default maximum number of simultaneous shared calls in one turn.
pub const DEFAULT_MAX_TOOL_CONCURRENCY: usize = 8;

impl AgentTool {
    /// Attach a parameter-aware concurrency declaration without changing the tool's schema.
    /// The classifier may be called more than once and must be side-effect free.
    pub fn with_concurrency_safety<F>(mut self, classify: F) -> Self
    where
        F: Fn(&JsonValue) -> ConcurrencySafety + Send + Sync + 'static,
    {
        self.execute = Arc::new(ClassifiedExecutor {
            execute: self.execute,
            classify,
        });
        self
    }

    /// Resolve explicit tool metadata, defaulting to exclusive execution.
    pub fn concurrency_safety(&self, params: &JsonValue) -> ConcurrencySafety {
        if self.execution_mode == Some(ToolExecutionMode::Sequential) {
            return ConcurrencySafety::Exclusive;
        }
        self.execute.concurrency_safety(params).unwrap_or({
            match self.execution_mode {
                Some(ToolExecutionMode::Parallel) => ConcurrencySafety::Shared,
                _ => ConcurrencySafety::Exclusive,
            }
        })
    }
}

struct ClassifiedExecutor<F> {
    execute: Arc<dyn AgentToolExecute>,
    classify: F,
}

impl<F> AgentToolExecute for ClassifiedExecutor<F>
where
    F: Fn(&JsonValue) -> ConcurrencySafety + Send + Sync,
{
    fn concurrency_safety(&self, params: &JsonValue) -> Option<ConcurrencySafety> {
        Some((self.classify)(params))
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        self.execute
            .execute(tool_call_id, params, signal, on_update)
    }
}
