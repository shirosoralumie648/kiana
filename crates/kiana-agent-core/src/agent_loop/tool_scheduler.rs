//! 按助手消息中的顺序准备工具，只有相邻且能共享的调用才合并为一组。
//! 组内完成事件可以交错，写入模型历史的结果和已计费用量须与原始调用位置对应。

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::join_all;

use super::{
    AgentContext, AgentEvent, AgentEventSink, AgentLoopConfig, AgentTool, AssistantMessage,
    CancellationToken, ExecutedToolCallBatch, FinalizedToolCallOutcome, PrepaidToolUsage,
    PreparedToolCall, ToolCallHooks, ToolExecutionScope, arguments_to_json,
    create_error_tool_result, create_tool_result_message, emit_skipped_tool_result,
    emit_tool_execution_end, emit_tool_execution_update, emit_tool_result_message,
    execute_prepared_tool_call, finalize_executed_tool_call, is_aborted, poll_steering,
    prepare_tool_call, tool_call_at, tool_call_content_indices,
};
use crate::types::{ConcurrencySafety, JsonValue, ToolExecutionMode};

pub(super) async fn execute_tool_calls(
    context: &AgentContext,
    assistant: &mut AssistantMessage,
    config: &AgentLoopConfig,
    signal: Option<CancellationToken>,
    emit: &AgentEventSink,
) -> ExecutedToolCallBatch {
    let scheduler = ToolScheduler {
        context,
        hooks: ToolCallHooks::from_config(config),
        signal,
        emit,
        sequential: config.tool_execution == Some(ToolExecutionMode::Sequential),
        limit: config.max_tool_concurrency.max(1),
        budget: config.budget.clone(),
        tool_context: Arc::new(context.clone()),
    };
    scheduler.run(assistant, config).await
}

struct ToolScheduler<'a> {
    context: &'a AgentContext,
    hooks: ToolCallHooks,
    signal: Option<CancellationToken>,
    emit: &'a AgentEventSink,
    sequential: bool,
    limit: usize,
    budget: Option<crate::budget::BudgetHandle>,
    tool_context: Arc<AgentContext>,
}

impl ToolScheduler<'_> {
    async fn run(
        &self,
        assistant: &mut AssistantMessage,
        config: &AgentLoopConfig,
    ) -> ExecutedToolCallBatch {
        let indices = tool_call_content_indices(assistant);
        let mut batch = ExecutedToolCallBatch {
            messages: Vec::with_capacity(indices.len()),
            prepaid: Vec::with_capacity(indices.len()),
            terminate: !indices.is_empty(),
            steering_messages: Vec::new(),
            skipped_by_steering_from: None,
        };
        let mut next = 0;
        // 准备阶段可能改写参数，使共享调用变为独占。保留准备结果，
        // 等前组结束后单独调度，避免同一调用再次触发审批或钩子。
        let mut deferred = None;
        while deferred.is_some() || next < indices.len() {
            if !batch.messages.is_empty() && !is_aborted(&self.signal) {
                batch.steering_messages =
                    wait_or_cancel(poll_steering(config), self.signal.as_ref())
                        .await
                        .unwrap_or_default();
            }
            if is_aborted(&self.signal) || !batch.steering_messages.is_empty() {
                let reason = if is_aborted(&self.signal) {
                    "Operation aborted"
                } else {
                    batch.skipped_by_steering_from = Some(batch.messages.len());
                    "Tool call skipped due to user steering"
                };
                batch.terminate = false;
                if let Some(prepared) = deferred {
                    let outcome = unexecuted(prepared, reason);
                    emit_tool_execution_end(&outcome, self.emit).await;
                    self.append_outcome(&mut batch, outcome, PrepaidToolUsage::default())
                        .await;
                }
                for &index in &indices[next..] {
                    let message = emit_skipped_tool_result(
                        tool_call_at(assistant, index),
                        reason,
                        false,
                        self.emit,
                    )
                    .await;
                    batch.messages.push(message);
                }
                break;
            }

            let group = self
                .prepare_group(assistant, &indices, &mut next, &mut deferred)
                .await;
            // 组内结束事件随调用完成发出。join_all 按原顺序返回，
            // 先把这一组的结果与用量一起写入批次，再检查新输入。
            let assistant = Arc::new(assistant.clone());
            let results =
                join_all(group.into_iter().map(|call| self.settle(&assistant, call))).await;
            for (result, prepaid) in results {
                self.append_outcome(&mut batch, result, prepaid).await;
            }
        }
        batch
    }

    async fn prepare_group(
        &self,
        assistant: &mut AssistantMessage,
        indices: &[usize],
        next: &mut usize,
        deferred: &mut Option<PreparedToolCall>,
    ) -> Vec<PreparedToolCall> {
        if let Some(call) = deferred.take() {
            return vec![call];
        }

        let mut group = Vec::new();
        while group.len() < self.limit && !is_aborted(&self.signal) {
            let Some(&index) = indices.get(*next) else {
                break;
            };
            let call = tool_call_at(assistant, index);
            let args = arguments_to_json(&call.arguments);
            let tool = self.tools().iter().find(|tool| tool.name == call.name);
            if !group.is_empty()
                && tool.is_none_or(|tool| self.classify(tool, &args) != ConcurrencySafety::Shared)
            {
                break;
            }
            *next += 1;
            let prepared = self.prepare(assistant, index, call, args).await;
            let exclusive = self.sequential
                || matches!(&prepared, PreparedToolCall::Prepared { tool, args, .. }
                    if self.classify(tool, args) == ConcurrencySafety::Exclusive);
            if exclusive && !group.is_empty() {
                *deferred = Some(prepared);
                break;
            }
            group.push(prepared);
            if exclusive {
                break;
            }
        }
        group
    }

    fn classify(&self, tool: &AgentTool, args: &JsonValue) -> ConcurrencySafety {
        if self.sequential {
            return ConcurrencySafety::Exclusive;
        }
        catch_unwind(AssertUnwindSafe(|| tool.concurrency_safety(args))).unwrap_or_default()
    }

    fn tools(&self) -> &[AgentTool] {
        self.context.tools.as_deref().unwrap_or_default()
    }

    async fn prepare(
        &self,
        assistant: &mut AssistantMessage,
        index: usize,
        call: crate::types::AgentToolCall,
        args: JsonValue,
    ) -> PreparedToolCall {
        // Start 表示进入准备阶段。参数校验或授权仍可能阻止执行器运行。
        (self.emit)(AgentEvent::ToolExecutionStart {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args,
        })
        .await;
        let prepared = prepare_tool_call(
            self.context,
            assistant,
            Some(index),
            &call,
            &self.hooks,
            self.signal.clone(),
            self.tools(),
        );
        match AssertUnwindSafe(prepared).catch_unwind().await {
            Ok(prepared) => prepared,
            Err(_) => PreparedToolCall::Immediate {
                tool_call: tool_call_at(assistant, index),
                result: Box::new(create_error_tool_result("Tool preparation panicked")),
                is_error: true,
            },
        }
    }

    async fn settle(
        &self,
        assistant: &Arc<AssistantMessage>,
        prepared: PreparedToolCall,
    ) -> (FinalizedToolCallOutcome, PrepaidToolUsage) {
        let (finalized, prepaid) = match &prepared {
            PreparedToolCall::Prepared { .. } if !is_aborted(&self.signal) => {
                let on_update = emit_tool_execution_update(prepared.tool_call(), self.emit);
                let scope = ToolExecutionScope::new(
                    prepared.tool_call().id.clone(),
                    assistant.clone(),
                    self.tool_context.clone(),
                    self.hooks.clone(),
                    self.budget.clone(),
                );
                let executed = ToolExecutionScope::run(
                    Some(scope.clone()),
                    execute_prepared_tool_call(&prepared, self.signal.clone(), &on_update),
                )
                .await;
                let finalized = finalize_executed_tool_call(
                    self.context,
                    assistant,
                    &prepared,
                    executed,
                    &self.hooks,
                    self.signal.clone(),
                )
                .await;
                let prepaid = scope.prepaid(finalized.result.usage.as_ref());
                (finalized, prepaid)
            }
            _ => (
                unexecuted(prepared, "Operation aborted"),
                PrepaidToolUsage::default(),
            ),
        };
        emit_tool_execution_end(&finalized, self.emit).await;
        (finalized, prepaid)
    }

    async fn append_outcome(
        &self,
        batch: &mut ExecutedToolCallBatch,
        outcome: FinalizedToolCallOutcome,
        prepaid: PrepaidToolUsage,
    ) {
        batch.terminate &= outcome.result.terminate == Some(true);
        let message = create_tool_result_message(&outcome);
        emit_tool_result_message(&message, self.emit).await;
        batch.messages.push(message);
        batch.prepaid.push(prepaid);
    }
}

fn unexecuted(prepared: PreparedToolCall, reason: &str) -> FinalizedToolCallOutcome {
    match prepared {
        PreparedToolCall::Immediate {
            tool_call,
            result,
            is_error,
        } => FinalizedToolCallOutcome {
            tool_call,
            result: *result,
            is_error,
            duration_ms: None,
        },
        PreparedToolCall::Prepared { tool_call, .. } => FinalizedToolCallOutcome {
            tool_call,
            result: create_error_tool_result(reason),
            is_error: true,
            duration_ms: None,
        },
    }
}

/// Give cooperative futures a chance to settle and preempt a pending future on cancellation.
pub(super) async fn wait_or_cancel<F: Future>(
    future: F,
    signal: Option<&CancellationToken>,
) -> Option<F::Output> {
    match signal {
        Some(signal) => tokio::select! {
            biased;
            value = future => Some(value),
            () = signal.cancelled() => None,
        },
        None => Some(future.await),
    }
}

/// Let a running executor or its update sink complete cooperative cleanup after cancellation.
pub(super) async fn wait_or_cancel_with_grace<F: Future>(
    future: F,
    signal: Option<&CancellationToken>,
) -> Option<F::Output> {
    const CANCELLATION_GRACE: Duration = Duration::from_millis(500);

    tokio::pin!(future);
    match wait_or_cancel(future.as_mut(), signal).await {
        Some(result) => Some(result),
        #[cfg(target_arch = "wasm32")]
        None => kiana_ai::web::timeout(CANCELLATION_GRACE, future)
            .await
            .ok(),
        #[cfg(not(target_arch = "wasm32"))]
        None => tokio::time::timeout(CANCELLATION_GRACE, future).await.ok(),
    }
}
