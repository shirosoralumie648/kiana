//! 子代理模型循环（生产入口）。
//!
//! 第 11 周只实现了 [`SubagentRuntime`]（工具池 / 权限 / 预算 / transcript），
//! 但没有驱动模型循环的入口；本模块补上这一层：
//!
//! 1. 用 [`kiana_agent_core::Agent`] 创建子代理 agent：system prompt 来自
//!    [`SubagentRuntime::system_prompt`]，工具来自运行时工具池（执行时统一经过
//!    [`SubagentRuntime::dispatch_tool`]，因此 allow/deny 与权限引擎仍然生效）；
//! 2. 订阅 agent 事件：`turnStart` 计 turn 并检查 `maxTurns`，`messageEnd` 增量写
//!    transcript，`turnEnd` 把 assistant `usage` 计入 token 预算（超限时中止 run）；
//! 3. prompt 结束后按最后的 assistant `stopReason` 写终态（completed / failed /
//!    cancelled）；yield 契约存在时把装配结果作为终态 `result`；
//! 4. 返回终态、完整消息、usage、receipts 与会话文件路径。
//!
//! 生产入口是 [`crate::agent_session::AgentSession::spawn_subagent`] /
//! [`crate::agent_session::AgentSession::spawn_named_subagent`]：SDK/CLI/RPC 前端无需
//! 自己拼 agent loop。审批在运行时分派工具时处理。headless 模式遇到 `Ask` 直接拒绝。
//! 交互模式通过审批代理等待本次调用的决定，缺少代理或绑定失效时不执行工具。

use std::sync::Arc;

use kiana_agent_core::ConcurrencySafety;
use kiana_agent_core::agent::{Agent, AgentInitialState, AgentOptions};
use kiana_agent_core::types::{
    AgentMessage, AgentTool, AgentToolError, AgentToolExecute, AgentToolResult,
    AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::models::thinking::clamp_thinking_level;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, JsonValue, Model, ModelThinkingLevel, StopReason,
    ThinkingLevel, Usage,
};
use kiana_policy::hooks::HookEvent;
use tokio_util::sync::CancellationToken;

use crate::agent_definition::AgentEffort;

use super::isolation::WorkspaceDeltaSummary;
use super::result::{
    ReceiptStatus, SubagentStopReason, SubagentTerminal, SubagentTerminalState, SubagentUsage,
    ToolReceipt,
};
use super::runtime::{SubagentError, SubagentRuntime};
use super::stages::ReviewGateSummary;
use super::yield_tool::{YieldAssembler, create_yield_tool_with_state};

mod events;
mod isolation_outcome;
mod request;

const MAX_STOP_HOOK_RERUNS: usize = 3;

/// 一次子代理运行的输入。
#[derive(Clone)]
pub struct SubagentRunOptions {
    /// 实际使用的模型（`AgentSession` 负责解析 `inherit` / `model:`）。
    pub model: Model,
    /// 覆盖角色及父会话的思考档位，实际档位按子模型能力钳制。
    pub thinking_level: Option<ThinkingLevel>,
    /// 覆盖流函数；`None` 时使用 kiana 的 `streamSimple` 规范实例。
    pub stream_fn: Option<kiana_agent_core::types::StreamFn>,
    /// 用户消息（任务描述）。
    pub prompt: String,
    /// 取消信号：触发后 abort 当前 run，终态为 cancelled。
    pub cancel: Option<CancellationToken>,
    /// 覆盖转发给 provider 的 session id；缺省用子会话 id。
    pub session_id: Option<String>,
}

/// 一次子代理运行的结果。
#[derive(Debug, Clone)]
pub struct SubagentRunOutcome {
    /// 终态（completed / failed / cancelled / timed_out）。
    pub terminal: SubagentTerminalState,
    /// 运行结束时的完整 transcript（含初始消息）。
    pub messages: Vec<AgentMessage>,
    /// 累计 usage。
    pub usage: SubagentUsage,
    /// 工具执行凭证。
    pub receipts: Vec<ToolReceipt>,
    /// Host-recorded contexts for signed Work receipt ranges.
    pub receipt_scopes: Vec<crate::receipt::WorkReceiptScope>,
    /// yield 契约存在时的装配输出。
    pub output: Option<JsonValue>,
    /// 终态验收报告（criteria 为空时是显式 `Unverified`）。
    pub acceptance: Option<crate::acceptance::AcceptanceReport>,
    /// 持久化会话文件（内存会话为 `None`）。
    pub session_file: Option<String>,
    /// 隔离工作区收尾结果（Shared / 无隔离时为 `None`）。
    pub isolation: Option<SubagentIsolationOutcome>,
    /// 子会话链接（父/子 session id、sidechain、agent 名与深度）。
    ///
    /// 产品的 `task` 工具据此在父会话追加 `kiana.subagent.spawned`，让 Worker 树
    /// 可以从会话文件重建（ADR-006）。
    pub link: crate::subagent::transcript::SubagentLink,
    /// staged review 门禁汇总（ADR-009）；非 staged 运行或未产出 review findings
    /// 时为 `None`。
    pub review_gate: Option<ReviewGateSummary>,
}

/// 隔离子代理工作区的收尾结果。
///
/// 有改动或无法捕获 delta 的工作区会被保留（ownership 记录标记 `retained`），
/// 调用方可以审阅、合并或 `resume_subagent`；确认无改动的工作区在终态后清理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentIsolationOutcome {
    /// 子代理工作目录（`IsolatedWorkspace::root`）。
    pub path: String,
    /// 实际后端（`git-worktree` / `reflink` / `overlayfs`）。
    pub backend: crate::subagent::isolation::IsolationBackend,
    /// 是否已标记为保留。
    pub retained: bool,
    /// 需要保留但 ownership 记录写入失败时的错误。
    ///
    /// 此时本进程仍靠 `Drop` 守卫保住工作区，但记录没有标记 `retained`，下一个进程
    /// 的 sweep 可能回收它；宿主必须能区分“无改动”与“保留失败”。
    pub retain_error: Option<String>,
    /// File changes captured against the workspace snapshot taken before this run.
    pub delta: Option<WorkspaceDeltaSummary>,
    /// Reason the runner could not capture an isolated workspace delta.
    pub delta_error: Option<String>,
}

/// 把运行时工具替换成经过 `dispatch_tool` 的执行器。
///
/// 直接克隆 `AgentTool` 会让 agent loop 绕过子代理的 allow/deny 与权限引擎；包一层后
/// schema / `prepareArguments` 不变，执行统一走运行时。
struct SubagentToolExecute {
    inner: Arc<dyn AgentToolExecute>,
    runtime: Arc<SubagentRuntime>,
    tool_name: String,
}

impl AgentToolExecute for SubagentToolExecute {
    fn concurrency_safety(&self, params: &JsonValue) -> Option<ConcurrencySafety> {
        self.inner.concurrency_safety(params)
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            self.runtime
                .dispatch_tool_with(tool_call_id, &self.tool_name, params, signal, on_update)
                .await
                .map_err(|error| AgentToolError {
                    message: error.to_string(),
                    name: Some("SubagentToolError".to_string()),
                    stack: None,
                })
        })
    }
}

fn wrap_tool(tool: &AgentTool, runtime: &Arc<SubagentRuntime>) -> AgentTool {
    let mut wrapped = tool.clone();
    wrapped.execute = Arc::new(SubagentToolExecute {
        inner: Arc::clone(&tool.execute),
        runtime: Arc::clone(runtime),
        tool_name: tool.name.clone(),
    });
    wrapped
}

/// assistant 消息里的可见文本。
pub(crate) fn assistant_text(message: Option<&AssistantMessage>) -> Option<String> {
    let message = message?;
    let text = message
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!text.is_empty()).then_some(text)
}

/// 把 yield 装配器的当前值导出（没有 label 时为 `None`）。
///
/// 走装配器自己的投影（含单 `result` label 的 schema 感知拆包），保证取消/失败
/// 路径与 `finish()` 成功路径给出同一种输出形状。
fn assembler_output(
    assembler: &Option<Arc<std::sync::Mutex<YieldAssembler>>>,
) -> Option<JsonValue> {
    let assembler = assembler.as_ref()?;
    let assembler = assembler
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if assembler.values().is_empty() {
        return None;
    }
    Some(assembler.output())
}

/// 校验候选终态的 yield 输出。未提交过可接受的输出时，保留正文回退。
fn finish_yield(
    assembler: Option<&std::sync::Mutex<YieldAssembler>>,
) -> Result<Option<JsonValue>, String> {
    let Some(assembler) = assembler else {
        return Ok(None);
    };
    let mut assembler = assembler
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if assembler.values().is_empty() && !assembler.accepted() {
        if assembler.attempted() && assembler.attempts_exhausted() {
            return Err(
                "yield schema validation failed: no submission was accepted before retries were exhausted"
                    .to_string(),
            );
        }
        return Ok(None);
    }
    // 已接受的空对象也需要通过最终校验，以便识别缺失的必填字段。
    assembler
        .finish()
        .map(|finished| Some(finished.output))
        .map_err(|error| error.to_string())
}

/// JSON 文本输出统一走 `kiana-json`：数字格式与键序必须复刻 `JSON.stringify`。
fn encode_json(value: &JsonValue) -> String {
    kiana_json::stringify(&kiana_json::normalize_numbers(value.clone()))
}

fn resolve_thinking_level(
    runtime: &SubagentRuntime,
    options: &SubagentRunOptions,
) -> Option<ModelThinkingLevel> {
    let requested = options
        .thinking_level
        .map(|level| match level {
            ThinkingLevel::Minimal => ModelThinkingLevel::Minimal,
            ThinkingLevel::Low => ModelThinkingLevel::Low,
            ThinkingLevel::Medium => ModelThinkingLevel::Medium,
            ThinkingLevel::High => ModelThinkingLevel::High,
            ThinkingLevel::Xhigh => ModelThinkingLevel::Xhigh,
            ThinkingLevel::Max => ModelThinkingLevel::Max,
        })
        .or_else(|| match runtime.definition().effort {
            Some(AgentEffort::Low) => Some(ModelThinkingLevel::Low),
            Some(AgentEffort::Medium) => Some(ModelThinkingLevel::Medium),
            Some(AgentEffort::High) => Some(ModelThinkingLevel::High),
            Some(AgentEffort::XHigh) => Some(ModelThinkingLevel::Xhigh),
            Some(AgentEffort::Max) => Some(ModelThinkingLevel::Max),
            // 数值 effort 表示 token 预算，没有对应的固定档位。
            Some(AgentEffort::Tokens(_)) | None => None,
        })
        .or(runtime.parent().thinking_level);
    requested.map(|level| clamp_thinking_level(&options.model, level))
}

/// 驱动一个子代理直到终态。
///
/// 运行前会写入 definition 的 `initialPrompt`（transcript 为空时）；运行期间 transcript
/// 增量落盘，因此进程内错误也不会丢失已产生的消息。
pub async fn run_subagent(
    runtime: Arc<SubagentRuntime>,
    options: SubagentRunOptions,
) -> Result<SubagentRunOutcome, SubagentError> {
    // 子会话初始 prompt 落盘失败必须中止：继续跑会让 Work 在缺 transcript 的
    // 情况下报成功，后续 resume/审计不可用（主会话路径同样把落盘错误当致命）。
    let _cleanup = runtime.worker_tools.cleanup_guard();
    runtime.seed_initial_prompt()?;
    let isolation_baseline = isolation_outcome::capture_run_baseline(&runtime).await;

    let yield_contract = runtime.yield_contract().cloned();
    // agent loop 按第一个同名工具解析调用；契约存在时同名的池工具（父会话/扩展注册的
    // `yield`）必须让位，否则模型的 yield 永远不会到达装配器。
    let mut tools: Vec<AgentTool> = runtime
        .tool_pool()
        .iter()
        .filter(|tool| yield_contract.is_none() || tool.name != "yield")
        .map(|tool| wrap_tool(tool, &runtime))
        .collect();
    let yield_assembler = yield_contract.map(|contract| {
        let (tool, assembler) = create_yield_tool_with_state(contract);
        tools.insert(0, tool);
        assembler
    });

    let state = AgentInitialState {
        system_prompt: Some(runtime.system_prompt()),
        model: Some(options.model.clone()),
        thinking_level: resolve_thinking_level(&runtime, &options),
        tools: Some(tools),
        messages: Some(repaired_initial_messages(runtime.messages())),
    };
    let stream = options
        .stream_fn
        .clone()
        .map_or_else(kiana_agent_core::stream_fn::require_default_stream_fn, Ok)
        .map_err(|error| SubagentError::Agent {
            message: error.to_string(),
        })?;
    let shared_budget = runtime.parent().shared_budget.clone();
    if let Some(budget) = &shared_budget {
        budget
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .on_model_changed(&options.model);
    }
    let agent = Agent::new(AgentOptions {
        initial_state: Some(state),
        stream_fn: Some(request::resilient_stream(
            stream,
            runtime.output_language().map(str::to_owned),
            runtime.work_control.get().cloned(),
        )),
        budget: shared_budget,
        // 子 Agent 是独立实例：父会话的凭据解析器（轮换/过期 token）必须一并继承。
        get_api_key: runtime.parent().get_api_key.clone(),
        session_id: Some(
            options
                .session_id
                .clone()
                .unwrap_or_else(|| runtime.transcript_link().child_session_id.clone()),
        ),
        ..Default::default()
    })
    .map_err(|error| SubagentError::Agent {
        message: error.to_string(),
    })?;

    let subscription = events::subscribe(&agent, &runtime);

    let cancel = options.cancel.unwrap_or_default();
    let mut prompt = options.prompt;
    if runtime.terminal().is_none()
        && let Some(context) = runtime.start_hook_context(&cancel).await
    {
        prompt.push_str("\n\n<hook-context>");
        prompt.push_str(&context);
        prompt.push_str("</hook-context>");
    }

    let mut reruns = 0;
    let (messages, output) = loop {
        if !cancel.is_cancelled() && runtime.terminal().is_none() {
            let request = agent.prompt_text(prompt);
            tokio::pin!(request);
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    agent.abort();
                    let _ = request.await;
                    Ok(())
                }
                result = &mut request => result,
            };
            if let Err(error) = result {
                runtime.fail(error.to_string());
            }
        }

        let messages = runtime.messages();
        let mut output = assembler_output(&yield_assembler);
        if cancel.is_cancelled() {
            runtime.cancel();
        } else if runtime.terminal().is_none() {
            let last_assistant = messages.iter().rev().find_map(AgentMessage::as_assistant);
            let stop_reason = last_assistant.map(|message| message.stop_reason);
            if matches!(stop_reason, None | Some(StopReason::ToolUse)) {
                events::finish_tool_turn(&runtime);
                if runtime.terminal().is_some() {
                    break (messages, output);
                }
            }
            match stop_reason {
                Some(StopReason::Error) => {
                    let error = last_assistant
                        .and_then(|message| message.error_message.clone())
                        .unwrap_or_else(|| "model error".to_string());
                    runtime.fail(error);
                }
                Some(StopReason::Aborted) => {
                    runtime.cancel();
                }
                Some(StopReason::Length) => {
                    let state = SubagentTerminalState::failed(
                        "model output was truncated at the token limit",
                    )
                    .with_stop_reason(SubagentStopReason::ModelLengthCapped)
                    .with_usage(runtime.usage_snapshot());
                    runtime.try_set_terminal(state);
                }
                _ => match finish_yield(yield_assembler.as_deref()) {
                    Err(error) => {
                        runtime.fail(error);
                    }
                    Ok(finished_output) => {
                        let last_text = assistant_text(last_assistant);
                        let feedback = match stop_reason {
                            Some(StopReason::Stop | StopReason::ToolUse) => {
                                runtime
                                    .stop_hook_feedback(reruns > 0, last_text.as_deref(), &cancel)
                                    .await
                            }
                            _ => None,
                        };
                        // Hook 执行期间，宿主仍可能取消或写入终态。
                        if runtime.terminal().is_none()
                            && !cancel.is_cancelled()
                            && let Some(feedback) = feedback
                        {
                            if reruns < MAX_STOP_HOOK_RERUNS {
                                reruns += 1;
                                prompt = feedback;
                                continue;
                            }
                            if let Some(notify) = &runtime.parent().notify_hook_warning {
                                notify(
                                    HookEvent::SubagentStop,
                                    format!(
                                        "Subagent stop hook retry limit ({MAX_STOP_HOOK_RERUNS}) reached"
                                    ),
                                );
                            }
                        }
                        output = finished_output.or(output);
                        if cancel.is_cancelled() {
                            runtime.cancel();
                        } else {
                            let result = output
                                .as_ref()
                                .map(encode_json)
                                .or(last_text)
                                .unwrap_or_else(|| "completed".to_string());
                            runtime.complete(result);
                        }
                    }
                },
            }
        }
        break (messages, output);
    };
    subscription.unsubscribe();
    runtime.worker_tools.close().await;

    let terminal = runtime
        .terminal()
        .unwrap_or_else(|| SubagentTerminalState::failed("subagent finished without a terminal"));
    // 被 abort 掉的在途工具调用不会留下 `ToolCallFinished`；按终态补一条凭证，
    // 否则 Work 证据会丢掉一个可能已经产生副作用的调用。
    let pending_status = match terminal.terminal {
        SubagentTerminal::Cancelled => ReceiptStatus::Cancelled,
        SubagentTerminal::TimedOut | SubagentTerminal::PollingTimedOut => ReceiptStatus::TimedOut,
        _ => ReceiptStatus::Unknown,
    };
    let receipts = runtime.finalize_pending_receipts(pending_status);
    let usage = runtime.usage_snapshot();
    // 验收必须在隔离工作区仍存在时完成：`file:` 类 criterion 直接读子代理的工作目录，
    // 而最后一个 Arc 释放时 `Drop` 会清理“没有改动”的工作区。
    let answer_value = output
        .clone()
        .or_else(|| terminal.result.clone().map(JsonValue::String));
    let acceptance = crate::acceptance::evaluate_acceptance(
        runtime.acceptance_criteria(),
        &crate::acceptance::AcceptanceContext::new(
            &runtime.parent().cwd,
            &runtime.execution_records(),
        )
        .with_answer(answer_value.as_ref()),
    );
    let isolation = isolation_outcome::finish(&runtime, isolation_baseline).await;
    let receipt_scopes = runtime.work_receipt_scopes();
    Ok(SubagentRunOutcome {
        terminal,
        messages,
        usage,
        receipts,
        receipt_scopes,
        output,
        acceptance: Some(acceptance),
        session_file: runtime.session_file(),
        isolation,
        link: runtime.transcript_link(),
        review_gate: None,
    })
}

/// 恢复运行时修复 tool_call / tool_result 配对（W-05）。
///
/// 崩溃可能留下“assistant 发起了 toolCall，但没有对应 toolResult”的 transcript。
/// 直接把这种历史放进 provider 请求会被拒绝（Anthropic 要求 tool_use 后紧跟
/// tool_result）。这里在**本次运行的初始状态**里为每个悬挂调用补一条失败结果，
/// 并丢弃找不到调用的孤儿结果；transcript 文件本身不写、不改，下次恢复会再次
/// 确定性地修复。
///
/// 合成结果明确说明“没有记录结果”，要求模型先检查工作区再重试，避免把不确定的
/// 副作用当成已完成。
pub fn repaired_initial_messages(messages: Vec<AgentMessage>) -> Vec<AgentMessage> {
    use kiana_ai::types::{
        AssistantContentBlock, Message, TextContent, TextKind, ToolResultMessage, ToolResultRole,
        UserContentBlock,
    };
    use std::collections::HashSet;

    use std::collections::HashMap;

    let mut call_ids: HashSet<String> = HashSet::new();
    for message in &messages {
        if let AgentMessage::Standard(Message::Assistant(assistant)) = message {
            for block in &assistant.content {
                if let AssistantContentBlock::ToolCall(call) = block {
                    call_ids.insert(call.id.clone());
                }
            }
        }
    }
    let mut results_by_id: HashMap<String, ToolResultMessage> = HashMap::new();
    for message in &messages {
        if let AgentMessage::Standard(Message::ToolResult(result)) = message
            && call_ids.contains(&result.tool_call_id)
        {
            results_by_id.insert(result.tool_call_id.clone(), result.clone());
        }
    }

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    // 结果统一在所属 assistant 消息之后、按 toolCall 顺序发出：悬空调用补合成的
    // 失败结果，已有结果原样移动。这样 provider 看到的永远是“assistant 调用 →
    // 按序结果”，后续遇到的真实 toolResult 都已消费（或是孤儿）而跳过。
    let mut repaired = Vec::with_capacity(messages.len());
    let mut consumed: HashSet<String> = HashSet::new();
    for message in messages {
        match message {
            AgentMessage::Standard(Message::ToolResult(_)) => {
                // 正常结果已在 assistant 处发出；走到这里的是孤儿或重复结果。
                continue;
            }
            AgentMessage::Standard(Message::Assistant(assistant)) => {
                let calls: Vec<(String, String)> = assistant
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        AssistantContentBlock::ToolCall(call) => {
                            Some((call.id.clone(), call.name.clone()))
                        }
                        _ => None,
                    })
                    .collect();
                repaired.push(AgentMessage::Standard(Message::Assistant(assistant)));
                for (tool_call_id, tool_name) in calls {
                    if !consumed.insert(tool_call_id.clone()) {
                        continue;
                    }
                    if let Some(result) = results_by_id.remove(&tool_call_id) {
                        repaired.push(AgentMessage::Standard(Message::ToolResult(result)));
                    } else {
                        repaired.push(AgentMessage::Standard(Message::ToolResult(
                            ToolResultMessage {
                                role: ToolResultRole::ToolResult,
                                tool_call_id,
                                tool_name,
                                content: vec![UserContentBlock::Text(TextContent {
                                    kind_text: TextKind::Text,
                                    text: "Tool call was interrupted before it completed; no result was recorded. Re-check the workspace state before retrying.".to_string(),
                                    text_signature: None,
                                })],
                                details: None,
                                usage: None,
                                nested_calls: None,
                                is_error: true,
                                timestamp,
                                duration_ms: None,
                            },
                        )));
                    }
                }
            }
            other => repaired.push(other),
        }
    }
    repaired
}

/// 从累计 usage 估算（测试/诊断用；运行路径直接使用 agent 上报的 usage）。
pub fn usage_from(messages: &[AgentMessage]) -> Usage {
    let mut usage = Usage::default();
    for message in messages {
        if let Some(assistant) = message.as_assistant() {
            usage.input = usage.input.saturating_add(assistant.usage.input);
            usage.output = usage.output.saturating_add(assistant.usage.output);
            usage.cache_read = usage.cache_read.saturating_add(assistant.usage.cache_read);
            usage.cache_write = usage
                .cache_write
                .saturating_add(assistant.usage.cache_write);
            usage.total_tokens = usage
                .total_tokens
                .saturating_add(assistant.usage.total_tokens);
        }
    }
    usage
}
