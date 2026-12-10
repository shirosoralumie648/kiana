use std::future::Future;

use kiana_ai::types::Usage;

use super::*;
use crate::budget::{BudgetHandle, BudgetStopReason, usage_token_count};

tokio::task_local! {
    static TOOL_EXECUTION_SCOPE: Option<ToolExecutionScope>;
    static SYNTHETIC_TOOL_PARENT: String;
}

/// The authorization and budget of the agent executing a tool.
#[derive(Clone)]
pub struct ToolExecutionScope {
    parent_id: String,
    assistant: Arc<AssistantMessage>,
    context: Arc<AgentContext>,
    hooks: ToolCallHooks,
    budget: Option<BudgetHandle>,
    credits: Arc<Mutex<ToolUsageCredits>>,
}

impl ToolExecutionScope {
    pub(super) fn new(
        parent_id: String,
        assistant: Arc<AssistantMessage>,
        context: Arc<AgentContext>,
        hooks: ToolCallHooks,
        budget: Option<BudgetHandle>,
    ) -> Self {
        Self {
            parent_id,
            assistant,
            context,
            hooks,
            budget,
            credits: Arc::default(),
        }
    }

    /// Returns the scope of the current tool executor.
    pub fn current() -> Option<Self> {
        TOOL_EXECUTION_SCOPE.try_with(Clone::clone).ok().flatten()
    }

    /// Restores a scope after dispatching an executor to a different task.
    pub async fn run<F: Future>(scope: Option<Self>, future: F) -> F::Output {
        TOOL_EXECUTION_SCOPE.scope(scope, future).await
    }

    /// Runs an internal operation through the current agent's regular tool authorization.
    pub async fn run_synthetic_tool(
        &self,
        tool_call: AgentToolCall,
        tool: AgentTool,
        signal: CancellationToken,
    ) -> Result<AgentToolCallOutcome, String> {
        if self.hooks.before_tool_call.is_none() || self.hooks.after_tool_call.is_none() {
            return Err("Session tool policy is unavailable for this model operation".to_string());
        }
        let options = RunToolCallOptions {
            tools: vec![tool],
            assistant_message: (*self.assistant).clone(),
            context: (*self.context).clone(),
            signal: Some(signal),
            on_update: None,
            before_tool_call: self.hooks.before_tool_call.clone(),
            after_tool_call: self.hooks.after_tool_call.clone(),
        };
        Ok(SYNTHETIC_TOOL_PARENT
            .scope(self.parent_id.clone(), run_tool_call(tool_call, options))
            .await)
    }

    /// Returns the ID of the tool that requested an internal operation.
    pub fn synthetic_tool_parent() -> Option<String> {
        SYNTHETIC_TOOL_PARENT.try_with(Clone::clone).ok()
    }

    /// Checks the active budget immediately before launching a model operation.
    pub fn additional_model_call_stop_reason(&self) -> Option<BudgetStopReason> {
        self.budget
            .as_ref()
            .and_then(|budget| lock(budget).additional_call_stop_reason())
    }

    /// Reports whether this tool can spend from a run budget.
    pub fn has_active_budget(&self) -> bool {
        self.budget.is_some()
    }

    pub(super) fn budget(&self) -> Option<BudgetHandle> {
        self.budget.clone()
    }

    /// Charges model usage before more operations in this tool can be admitted.
    pub fn record_model_usage(&self, usage: &Usage) {
        if let Some(budget) = &self.budget {
            let mut budget = lock(budget);
            budget.record_usage(usage);
            let mut credits = lock(&self.credits);
            let prepaid = &mut credits.direct;
            prepaid.tokens = prepaid.tokens.saturating_add(usage_token_count(usage));
            prepaid.cost += usage.cost.total;
        }
    }

    /// Records usage from a nested result whose usage is appended to the transcript separately.
    pub fn record_nested_tool_usage(&self, usage: &Usage) {
        if let Some(budget) = &self.budget {
            lock(budget).record_usage(usage);
        }
    }

    pub(super) fn prepaid(&self, reported_usage: Option<&Usage>) -> PrepaidToolUsage {
        let credits = lock(&self.credits);
        if credits.direct.is_empty()
            && let Some(usage) = reported_usage
            && let Some((_, prepaid)) = credits.nested.iter().find(|(nested, _)| nested == usage)
        {
            return *prepaid;
        }
        credits.direct
    }

    pub(super) fn credit_forwarded_usage(&self, usage: &Usage, prepaid: PrepaidToolUsage) {
        if !prepaid.is_empty() {
            lock(&self.credits).nested.push((usage.clone(), prepaid));
        }
    }
}

#[derive(Default)]
struct ToolUsageCredits {
    direct: PrepaidToolUsage,
    // A caller can forward its nested result verbatim. Its own unrelated usage
    // must still be charged even if a nested call also reported usage.
    nested: Vec<(Usage, PrepaidToolUsage)>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct PrepaidToolUsage {
    tokens: u64,
    cost: f64,
}

impl PrepaidToolUsage {
    fn is_empty(self) -> bool {
        self.tokens == 0 && self.cost == 0.0
    }

    pub(super) fn deduct(self, usage: &Usage) -> Usage {
        let mut remaining = Usage {
            total_tokens: usage_token_count(usage).saturating_sub(self.tokens),
            ..Usage::default()
        };
        remaining.cost.total = (usage.cost.total - self.cost).max(0.0);
        remaining
    }
}
