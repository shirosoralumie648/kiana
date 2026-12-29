//! 通过任务局部变量向嵌套调用传递工具上下文、父调用标识和预算。
//! 当前作用域单独跟踪已记账用量，外层转发同一结果时扣除这部分，防止重复计费。

use std::future::Future;

use kiana_ai::types::Usage;

use super::*;
use crate::budget::{BudgetHandle, BudgetStopReason, usage_token_count};

tokio::task_local! {
    static HOOK_LEASE: ToolHookLease;
    static TOOL_EXECUTION_SCOPE: Option<ToolExecutionScope>;
    static SYNTHETIC_TOOL_PARENT: String;
}

/// The authorization and budget of the agent executing a tool.
#[derive(Clone)]
pub struct ToolExecutionScope {
    parent_id: String,
    model_dispatched: bool,
    assistant: Arc<AssistantMessage>,
    context: Arc<AgentContext>,
    hooks: ToolCallHooks,
    budget: Option<BudgetHandle>,
    credits: Arc<Mutex<ToolUsageCredits>>,
}

impl ToolExecutionScope {
    pub(super) fn new(
        parent_id: String,
        model_dispatched: bool,
        assistant: Arc<AssistantMessage>,
        context: Arc<AgentContext>,
        hooks: ToolCallHooks,
        budget: Option<BudgetHandle>,
    ) -> Self {
        Self {
            parent_id,
            model_dispatched,
            assistant,
            context,
            hooks,
            budget,
            credits: Arc::default(),
        }
    }

    pub(super) fn new_nested(
        parent_id: String,
        assistant: Arc<AssistantMessage>,
        context: Arc<AgentContext>,
        hooks: ToolCallHooks,
        budget: Option<BudgetHandle>,
    ) -> Self {
        Self::new(parent_id, false, assistant, context, hooks, budget)
    }

    /// Tool call id of this execution (the `tool_call_id` of the tool span).
    pub fn tool_call_id(&self) -> &str {
        &self.parent_id
    }

    /// Assistant message for a tool dispatched directly by the model's turn.
    /// Nested and synthetic tool calls do not inherit this provenance.
    pub fn model_assistant(&self) -> Option<&AssistantMessage> {
        self.model_dispatched.then_some(&self.assistant)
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

/// Private host resources attached to one prepared call. Dropping a deferred,
/// blocked, panicking or cancelled call drops its guard without faking an after-hook.
/// Model-supplied call IDs are never used to find the guard.
#[derive(Clone, Default)]
pub struct ToolHookLease(Arc<ToolHookResources>);

type CallResource = std::sync::OnceLock<Box<dyn std::any::Any + Send + Sync>>;

#[derive(Default)]
struct ToolHookResources {
    guard: CallResource,
    evidence: CallResource,
}

impl ToolHookLease {
    pub(super) async fn scope<F: Future>(&self, future: F) -> F::Output {
        HOOK_LEASE.scope(self.clone(), future).await
    }

    /// Capture before crossing a task or thread boundary.
    pub fn current() -> Option<Self> {
        HOOK_LEASE.try_with(Clone::clone).ok()
    }

    /// Install one guard for the duration of this call, returning false on a duplicate.
    pub fn retain<T: Send + Sync + 'static>(&self, guard: T) -> bool {
        self.0.guard.set(Box::new(guard)).is_ok()
    }

    /// Borrow the guard installed by the corresponding before-hook.
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.0.guard.get()?.downcast_ref()
    }

    /// Attach private evidence at the point a tool commits its effect.
    pub fn record_effect<T: Send + Sync + 'static>(&self, evidence: T) {
        drop(self.0.evidence.set(Box::new(evidence)));
    }

    /// Borrow evidence for this exact call, without passing it through tool output.
    pub fn effect<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.0.evidence.get()?.downcast_ref()
    }
}

/// 在工具执行期间持续把 `onUpdate` 事件按提交顺序 await 掉。
///
/// 与 `execute()` 通过 `tokio::join!` 并发推进：长耗时工具（bash、编辑）的进度事件在
/// 运行中就送达宿主，而不是等工具 settle 后一次性补发。事件之间仍保持提交顺序。
pub(super) async fn drain_tool_updates(updates: Arc<Mutex<ToolUpdateCollection>>) {
    loop {
        let (pending, done, notify) = {
            let mut state = lock(&updates);
            let pending = std::mem::take(&mut state.events);
            let done = !state.accepting && state.in_flight == 0;
            (pending, done, Arc::clone(&state.notify))
        };
        for event in pending {
            event.await;
        }
        if done {
            return;
        }
        notify.notified().await;
    }
}
