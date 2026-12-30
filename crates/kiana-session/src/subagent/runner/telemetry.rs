//! 子代理事件流到遥测（span、turn 计时、模型/工具调用收尾）的桥接。
//!
//! 与主会话的 `agent_events/telemetry.rs` 同构，但状态挂在子代理自己的
//! `SessionTelemetry` 上：子 span 的 `gen_ai.conversation.id` 是子会话编号，
//! 另带 `kiana.conversation.parent_id` 指回父会话；根 span 通过子遥测创建时的
//! 父 span 挂在父会话当前活跃 span 下，因此与父任务在同一个 trace 里。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kiana_agent_core::agent::{Agent, AgentListener, Subscription};
use kiana_agent_core::run_collector::{tool_status_error_type, tool_status_from_event};
use kiana_agent_core::types::{AgentEvent, AgentMessage, StreamFn};
use kiana_agent_core::{ApiCallRecord, SessionSpan, SessionTelemetry, ToolCallRecord, TurnTracker};
use kiana_ai::request_policy::account_provider_usage;
use kiana_ai::types::{AssistantMessage, AssistantMessageEvent, Model, StopReason};
use kiana_telemetry::{AttributeValue, SpanAttributes};

use super::*;

/// 给生产入口注入子代理遥测：子会话编号、父会话编号与 Work 工单上下文。
/// 子 span 挂在父会话当前活跃 span 下（同一 trace），`gen_ai.conversation.id`
/// 写子会话编号，另带 `kiana.conversation.parent_id` 指回父会话。
pub(crate) fn attach(parent: &Arc<SessionTelemetry>, runtime: &SubagentRuntime) {
    let link = runtime.transcript_link();
    let telemetry = parent.child(
        link.child_session_id.as_str(),
        link.parent_session_id.as_str(),
    );
    if let Some((work_id, run_id)) = runtime.work_context() {
        telemetry.set_work_context(work_id, run_id);
    }
    runtime.set_telemetry(telemetry);
}

/// 子代理的流函数：重试在内层，遥测包装放在重试外层，一次模型请求（含重试）
/// 只开一个 chat span，与主会话 `core_init` 的包装顺序一致。
pub(super) fn stream(stream: StreamFn, runtime: &SubagentRuntime) -> StreamFn {
    let stream = super::request::resilient_stream(
        stream,
        runtime.output_language().map(str::to_owned),
        runtime.work_control.get().cloned(),
        crate::background::closeout::current_task_grant(),
    );
    match runtime.telemetry() {
        Some(telemetry) => crate::agent_session::telemetry_stream::wrap(stream, &telemetry),
        None => stream,
    }
}

struct SubagentTelemetryState {
    telemetry: Arc<SessionTelemetry>,
    runtime: Arc<SubagentRuntime>,
    model: Model,
    agent_run_span: Mutex<Option<SessionSpan>>,
    turn_span: Mutex<Option<SessionSpan>>,
    turn_tracker: Mutex<Option<TurnTracker>>,
    turn_index: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 订阅子代理事件写遥测。没有注入遥测句柄时返回空句柄（直接调用
/// `run_subagent` 的测试路径）。
pub(super) fn subscribe(
    agent: &Agent,
    runtime: &Arc<SubagentRuntime>,
    model: &Model,
) -> TelemetrySubscription {
    let Some(telemetry) = runtime.telemetry() else {
        return TelemetrySubscription { inner: None };
    };
    let state = Arc::new(SubagentTelemetryState {
        telemetry,
        runtime: Arc::clone(runtime),
        model: model.clone(),
        agent_run_span: Mutex::new(None),
        turn_span: Mutex::new(None),
        turn_tracker: Mutex::new(None),
        turn_index: AtomicU64::new(0),
    });
    let listener_state = Arc::clone(&state);
    let listener: AgentListener = Arc::new(move |event, _signal| {
        let state = Arc::clone(&listener_state);
        Box::pin(async move {
            observe(&state, event).await;
        })
    });
    let subscription = agent.subscribe(listener);
    TelemetrySubscription {
        inner: Some(TelemetrySubscriptionInner {
            subscription,
            state,
        }),
    }
}

/// 遥测订阅句柄：运行循环退出后调用 [`Self::finish`] 退订并收尾未关闭的 span。
pub(super) struct TelemetrySubscription {
    inner: Option<TelemetrySubscriptionInner>,
}

struct TelemetrySubscriptionInner {
    subscription: Subscription,
    state: Arc<SubagentTelemetryState>,
}

impl TelemetrySubscription {
    /// 退订；若 `AgentEnd` 没有到达（例如 prompt 阶段直接失败），把仍打开的
    /// turn/模型/工具 span 标记中断并结算，避免导出半截 span。
    pub(super) async fn finish(self) {
        let Some(inner) = self.inner else {
            return;
        };
        inner.subscription.unsubscribe();
        let state = &inner.state;
        state.telemetry.interrupt_open_spans().await;
        let turn = lock(&state.turn_span).take();
        if let Some(turn) = turn {
            turn.finish_interrupted().await;
        }
        let span = lock(&state.agent_run_span).take();
        if let Some(span) = span {
            span.finish_interrupted().await;
        }
        state.telemetry.end_agent_run();
    }
}

async fn observe(state: &SubagentTelemetryState, event: AgentEvent) {
    match event {
        AgentEvent::AgentStart => {
            if let Ok(span) = state.telemetry.begin_agent_run("kiana").await {
                *lock(&state.agent_run_span) = Some(span);
            }
        }
        AgentEvent::TurnStart => {
            *lock(&state.turn_tracker) = Some(TurnTracker::new());
            let turn_index = state.turn_index.fetch_add(1, Ordering::SeqCst);
            let model = state.model.id.clone();
            if let Ok(span) = state.telemetry.begin_turn(turn_index, &model).await {
                *lock(&state.turn_span) = Some(span);
            }
        }
        AgentEvent::MessageUpdate {
            assistant_message_event,
            ..
        } => observe_message_update(state, &assistant_message_event),
        AgentEvent::TurnEnd { message, .. } => observe_turn_end(state, &message).await,
        AgentEvent::MessageEnd { message } => {
            if let Some(assistant) = message.as_assistant() {
                observe_assistant_end(state, assistant).await;
            }
        }
        AgentEvent::ToolExecutionStart {
            tool_call_id,
            tool_name,
            args,
        } => {
            state
                .telemetry
                .begin_tool_call_with_args(&tool_call_id, &tool_name, Some(&args))
                .await;
        }
        AgentEvent::ToolExecutionEnd {
            tool_call_id,
            tool_name,
            result,
            is_error,
            duration_ms,
        } => {
            observe_tool_end(
                state,
                &tool_call_id,
                &tool_name,
                &result,
                is_error,
                duration_ms,
            )
            .await;
        }
        AgentEvent::AgentEnd { messages } => observe_agent_end(state, &messages).await,
        _ => {}
    }
}

fn observe_message_update(state: &SubagentTelemetryState, event: &AssistantMessageEvent) {
    state.telemetry.record_sse_event_current(event.kind());
    let meaningful = match event {
        AssistantMessageEvent::TextDelta { delta, .. } if !delta.is_empty() => {
            !delta.trim().is_empty()
        }
        AssistantMessageEvent::ThinkingDelta { delta, .. } if !delta.is_empty() => false,
        AssistantMessageEvent::ToolCallDelta { delta, .. } if !delta.is_empty() => true,
        _ => return,
    };
    if let Some(tracker) = lock(&state.turn_tracker).as_mut() {
        tracker.record_token(meaningful);
    }
}

async fn observe_turn_end(state: &SubagentTelemetryState, message: &AgentMessage) {
    let tracker = lock(&state.turn_tracker).take();
    let turn_span = lock(&state.turn_span).take();
    if let Some(tracker) = tracker {
        let stop_reason = message
            .as_assistant()
            .map(|assistant| stop_reason_label(assistant.stop_reason));
        state
            .telemetry
            .finish_turn(turn_span, &tracker, stop_reason.as_deref())
            .await;
    } else {
        state.telemetry.end_turn();
    }
}

async fn observe_assistant_end(state: &SubagentTelemetryState, assistant: &AssistantMessage) {
    let (error_type, error_message) = match assistant.stop_reason {
        StopReason::Error => {
            let message = assistant
                .error_message
                .clone()
                .unwrap_or_else(|| "provider call failed".to_string());
            let error_type =
                kiana_telemetry::error_class::classify_error(None, &message).to_string();
            (Some(error_type), Some(message))
        }
        StopReason::Aborted => (
            Some("cancelled".to_string()),
            Some(
                assistant
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "operation aborted".to_string()),
            ),
        ),
        _ => (None, None),
    };
    let accounted = account_provider_usage(&state.model, &assistant.usage, None);
    let (ttft_ms, ttfm_ms) = lock(&state.turn_tracker)
        .as_ref()
        .map(|tracker| (tracker.ttft_ms(), tracker.ttfm_ms()))
        .unwrap_or_default();
    state
        .telemetry
        .finish_api_call_with_assistant(
            &ApiCallRecord {
                provider: assistant.provider.clone(),
                model: assistant.model.clone(),
                response_model: assistant.response_model.clone(),
                duration_ms: assistant.duration_ms.unwrap_or(0.0),
                ttft_ms,
                ttfm_ms,
                usage: accounted.usage,
                cost_source: Some(accounted.cost_source.as_str().to_string()),
                stop_reason: Some(stop_reason_label(assistant.stop_reason)),
                error_type,
                error_message,
            },
            Some(assistant),
        )
        .await;
}

async fn observe_tool_end(
    state: &SubagentTelemetryState,
    tool_call_id: &str,
    tool_name: &str,
    result: &serde_json::Value,
    is_error: bool,
    duration_ms: Option<f64>,
) {
    let status = tool_status_from_event(result, is_error, duration_ms);
    let error_type = tool_status_error_type(status).map(str::to_string);
    state
        .telemetry
        .finish_tool_call_with_result(
            &ToolCallRecord {
                tool_name: tool_name.to_string(),
                tool_call_id: tool_call_id.to_string(),
                status,
                duration_ms: duration_ms.unwrap_or(0.0),
                error_type,
            },
            Some(result),
        )
        .await;
}

/// 与主会话一致的停止原因标签（子代理模块看不到 `agent_session` 里的私有函数）。
fn stop_reason_label(reason: StopReason) -> String {
    match reason {
        StopReason::Pending => "pending",
        StopReason::Stop => "stop",
        StopReason::Length => "length",
        StopReason::ToolUse => "tool_use",
        StopReason::Error => "error",
        StopReason::Aborted => "aborted",
        StopReason::Deferred => "deferred",
        StopReason::TurnCapped => "turn_capped",
        StopReason::TokenCapped => "token_capped",
        StopReason::CostCapped => "cost_capped",
        StopReason::TimeCapped => "time_capped",
    }
    .to_string()
}

/// 整次运行的停止原因：正常、取消、轮数上限、预算上限、报错。
fn run_stop_reason(
    state: &SubagentTelemetryState,
    messages: &[AgentMessage],
) -> (&'static str, String) {
    if let Some(assistant) = messages
        .iter()
        .rev()
        .find_map(|message| message.as_assistant())
    {
        match assistant.stop_reason {
            StopReason::Aborted => return ("cancelled", "run cancelled".to_string()),
            StopReason::Error => {
                let message = assistant
                    .error_message
                    .as_deref()
                    .unwrap_or("provider call failed");
                return ("error", state.telemetry.scrub_error_message(message));
            }
            StopReason::TurnCapped => {
                return ("turn_limit", "turn budget exhausted".to_string());
            }
            StopReason::TokenCapped
            | StopReason::CostCapped
            | StopReason::TimeCapped
            | StopReason::Length => {
                return ("budget_limit", "budget exhausted".to_string());
            }
            _ => {}
        }
    }
    if let Some(terminal) = state.runtime.terminal() {
        match terminal.terminal {
            SubagentTerminal::Cancelled => return ("cancelled", "run cancelled".to_string()),
            SubagentTerminal::TimedOut | SubagentTerminal::PollingTimedOut => {
                return ("cancelled", "run timed out".to_string());
            }
            SubagentTerminal::Failed => {
                let message = terminal.error.as_deref().unwrap_or("subagent run failed");
                return ("error", state.telemetry.scrub_error_message(message));
            }
            SubagentTerminal::Completed => {}
        }
    }
    ("normal", String::new())
}

async fn observe_agent_end(state: &SubagentTelemetryState, messages: &[AgentMessage]) {
    state.telemetry.interrupt_open_spans().await;
    let agent_run_span = lock(&state.agent_run_span).take();
    let (reason, message) = run_stop_reason(state, messages);
    if let Some(span) = agent_run_span {
        let mut attributes = SpanAttributes::new();
        attributes.insert(
            "kiana.run.stop_reason".into(),
            AttributeValue::String(reason.to_string()),
        );
        span.span().set_attributes(attributes);
        if reason == "normal" {
            span.finish().await;
        } else {
            span.finish_with_error(reason, &message).await;
        }
    }
    state.telemetry.end_agent_run();
}
