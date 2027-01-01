//! 按助手消息中的顺序准备工具，只有相邻且能共享的调用才合并为一组。
//! 组内完成事件可以交错，写入模型历史的结果和已计费用量须与原始调用位置对应。

use std::collections::HashMap;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::join_all;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::argument_repair::{RepairedToolCall, repair_tool_call};
use super::{
    AgentContext, AgentEvent, AgentEventSink, AgentLoopConfig, AgentTool, AssistantMessage,
    CancellationToken, ExecutedToolCallBatch, FinalizedToolCallOutcome, PrepaidToolUsage,
    PreparedToolCall, RunQueues, ToolCallHooks, ToolExecutionScope, append_note_to_result,
    arguments_to_json, create_error_tool_result, create_tool_result_message,
    emit_skipped_tool_result, emit_tool_execution_end, emit_tool_execution_update,
    emit_tool_result_message, execute_prepared_tool_call, finalize_executed_tool_call, is_aborted,
    lock, prepare_tool_call, tool_call_at, tool_call_content_indices,
};
use crate::agent::turn_hook::HookContexts;
use crate::types::{ConcurrencySafety, JsonValue, ToolExecutionMode};

/// 同一联网/MCP 服务在单轮内的默认并发上限，不超过会话的 `max_tool_concurrency`。
const SERVICE_CONCURRENCY_LIMIT: usize = 4;

pub(super) async fn execute_tool_calls(
    context: Arc<AgentContext>,
    assistant: &mut AssistantMessage,
    config: &AgentLoopConfig,
    queues: &RunQueues,
    signal: Option<CancellationToken>,
    emit: &AgentEventSink,
    hook_contexts: HookContexts,
) -> ExecutedToolCallBatch {
    let scheduler = ToolScheduler {
        context,
        hooks: ToolCallHooks::from_config(config),
        signal,
        emit,
        sequential: config.tool_execution == Some(ToolExecutionMode::Sequential),
        limit: config.max_tool_concurrency.max(1),
        budget: config.budget.clone(),
        hook_contexts,
        service_limits: Mutex::new(HashMap::new()),
    };
    scheduler.run(assistant, queues).await
}

struct ToolScheduler<'a> {
    context: Arc<AgentContext>,
    hooks: ToolCallHooks,
    signal: Option<CancellationToken>,
    emit: &'a AgentEventSink,
    sequential: bool,
    limit: usize,
    budget: Option<crate::budget::BudgetHandle>,
    hook_contexts: HookContexts,
    service_limits: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl ToolScheduler<'_> {
    async fn run(
        &self,
        assistant: &mut AssistantMessage,
        queues: &RunQueues,
    ) -> ExecutedToolCallBatch {
        let indices = tool_call_content_indices(assistant);
        let mut batch = ExecutedToolCallBatch {
            messages: Vec::with_capacity(indices.len()),
            prepaid: Vec::with_capacity(indices.len()),
            terminate: !indices.is_empty(),
            stop_turn: false,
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
                    wait_or_cancel(queues.poll_steering(), self.signal.as_ref())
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
            let repaired = repair_tool_call(self.tools(), &call);
            let args = arguments_to_json(&repaired.call.arguments);
            let tool = self.tools().iter().find(|tool| tool.name == call.name);
            if !group.is_empty()
                && tool.is_none_or(|tool| self.classify(tool, &args) != ConcurrencySafety::Shared)
            {
                break;
            }
            *next += 1;
            let prepared = self.prepare(assistant, index, repaired).await;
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
        repaired: RepairedToolCall,
    ) -> PreparedToolCall {
        // Start 表示进入准备阶段，参数是修复后的实际调用内容。
        let call = repaired.call.clone();
        (self.emit)(AgentEvent::ToolExecutionStart {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args: arguments_to_json(&call.arguments),
        })
        .await;
        let prepared = prepare_tool_call(
            self.hook_contexts.before.select(&self.context),
            assistant,
            Some(index),
            repaired,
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
                stop_turn: false,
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
                match self
                    .wait_for_service_slot(prepared.tool_call().name.as_str())
                    .await
                {
                    Ok(_permit) if !is_aborted(&self.signal) => {
                        let on_update = emit_tool_execution_update(prepared.tool_call(), self.emit);
                        let scope = ToolExecutionScope::new(
                            prepared.tool_call().id.clone(),
                            true,
                            assistant.clone(),
                            Arc::clone(&self.context),
                            self.hooks.clone(),
                            self.budget.clone(),
                        );
                        let executed = ToolExecutionScope::run(
                            Some(scope.clone()),
                            execute_prepared_tool_call(&prepared, self.signal.clone(), &on_update),
                        )
                        .await;
                        let finalized = finalize_executed_tool_call(
                            self.hook_contexts.after.select(&self.context),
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
                }
            }
            _ => (
                unexecuted(prepared, "Operation aborted"),
                PrepaidToolUsage::default(),
            ),
        };
        emit_tool_execution_end(&finalized, self.emit).await;
        (finalized, prepaid)
    }

    /// 同一服务（联网查询或同一个 MCP server）在单轮内共享并发上限。
    /// 返回 `Err(())` 表示等待名额时被取消。
    async fn wait_for_service_slot(
        &self,
        tool_name: &str,
    ) -> Result<Option<OwnedSemaphorePermit>, ()> {
        let Some(key) = service_key(tool_name) else {
            return Ok(None);
        };
        let semaphore = {
            let mut limits = lock(&self.service_limits);
            Arc::clone(limits.entry(key).or_insert_with(|| {
                Arc::new(Semaphore::new(self.limit.min(SERVICE_CONCURRENCY_LIMIT)))
            }))
        };
        match wait_or_cancel(semaphore.acquire_owned(), self.signal.as_ref()).await {
            Some(Ok(permit)) => Ok(Some(permit)),
            Some(Err(_)) => Ok(None),
            None => Err(()),
        }
    }

    async fn append_outcome(
        &self,
        batch: &mut ExecutedToolCallBatch,
        outcome: FinalizedToolCallOutcome,
        prepaid: PrepaidToolUsage,
    ) {
        batch.terminate &= outcome.result.terminate == Some(true);
        batch.stop_turn |= outcome.stop_turn;
        let message = create_tool_result_message(&outcome);
        emit_tool_result_message(&message, self.emit).await;
        batch.messages.push(message);
        batch.prepaid.push(prepaid);
    }
}

/// 联网查询和 MCP 工具按服务归桶；MCP 工具名是 `mcp__<server>__<tool>`。
fn service_key(tool_name: &str) -> Option<String> {
    if matches!(tool_name, "web_search" | "web_fetch") {
        return Some(tool_name.to_owned());
    }
    if let Some(rest) = tool_name.strip_prefix("mcp__") {
        let server = rest.split("__").next().unwrap_or(rest);
        return Some(format!("mcp__{server}"));
    }
    None
}

fn unexecuted(prepared: PreparedToolCall, reason: &str) -> FinalizedToolCallOutcome {
    match prepared {
        PreparedToolCall::Immediate {
            tool_call,
            result,
            is_error,
            stop_turn,
        } => FinalizedToolCallOutcome {
            tool_call,
            result: *result,
            is_error,
            duration_ms: None,
            stop_turn,
        },
        PreparedToolCall::Prepared {
            tool_call,
            repair_note,
            ..
        } => {
            let mut result = create_error_tool_result(reason);
            if let Some(note) = repair_note.as_deref() {
                append_note_to_result(&mut result, note);
            }
            FinalizedToolCallOutcome {
                tool_call,
                result,
                is_error: true,
                duration_ms: None,
                stop_turn: false,
            }
        }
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
