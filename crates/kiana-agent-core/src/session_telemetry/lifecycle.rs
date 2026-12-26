//! 模型与工具 span 的生命周期配对：开始时建 span，结束时补属性收尾。

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_ai::types::{AssistantMessage, TranscriptContext};
use kiana_telemetry::error_class;
use kiana_telemetry::otel::{derive_span_id, derive_trace_id};
use kiana_telemetry::w3c::{SpanId, TraceContext, TraceId, TraceParent};
use kiana_telemetry::{AttributeValue, SpanAttributes, names};
use serde_json::Value;

use super::{
    ApiCallRecord, CompactionRecord, HookRunRecord, SessionSpan, SessionTelemetry, ToolCallRecord,
};
use crate::session_telemetry::content;
use crate::session_telemetry::records::{api_call_attributes, tool_call_attributes};
use crate::session_telemetry::timing::{in_time_window, time_window};

/// 一个尚未收尾的模型请求 span 及其模型标识。
pub(crate) struct OpenModelCall {
    pub span: SessionSpan,
}

#[derive(Default)]
pub(crate) struct LifecycleState {
    pub open_models: VecDeque<OpenModelCall>,
    pub open_tools: HashMap<String, SessionSpan>,
    pub tool_trace_contexts: HashMap<String, TraceContext>,
    /// 上一次写入 span 全文的系统提示哈希；未变化时只写哈希。
    pub system_prompt_hash: Option<String>,
    /// 上一次写入 span 全文的工具定义哈希；未变化时只写哈希。
    pub tool_definitions_hash: Option<String>,
}

pub(crate) fn lock_state(mutex: &Mutex<LifecycleState>) -> MutexGuard<'_, LifecycleState> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn epoch_ms_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64() * 1_000.0)
        .unwrap_or(0.0)
}

pub(crate) fn span_w3c_context(span: &dyn kiana_telemetry::TelemetrySpan) -> Option<TraceContext> {
    let id = span.span_context_id();
    if id.trace_id.is_empty() || id.span_id.is_empty() {
        return None;
    }
    Some(TraceContext {
        traceparent: TraceParent {
            version: 0,
            trace_id: TraceId::from_hex(&derive_trace_id(&id.trace_id))?,
            span_id: SpanId::from_hex(&derive_span_id(&id.span_id))?,
            flags: 1,
        },
        tracestate: None,
    })
}

fn tool_initial_attributes(tool_name: &str, tool_call_id: &str) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    attributes.insert(
        "gen_ai.operation.name".into(),
        AttributeValue::String("execute_tool".into()),
    );
    attributes.insert(
        "gen_ai.tool.name".into(),
        AttributeValue::String(tool_name.to_string()),
    );
    attributes.insert(
        "gen_ai.tool.call.id".into(),
        AttributeValue::String(tool_call_id.to_string()),
    );
    attributes.insert(
        "kiana.tool.kind".into(),
        AttributeValue::String(names::tool_kind(tool_name).to_string()),
    );
    attributes
}

impl SessionTelemetry {
    /// 模型请求发出时立即开启 `chat <model>` span，记入待收尾队列。
    pub async fn begin_api_call(&self, context: &TranscriptContext, provider: &str, model: &str) {
        let mut attributes = SpanAttributes::new();
        attributes.insert(
            "gen_ai.operation.name".into(),
            AttributeValue::String("chat".into()),
        );
        attributes.insert(
            "gen_ai.provider.name".into(),
            AttributeValue::String(provider.to_string()),
        );
        attributes.insert(
            "gen_ai.request.model".into(),
            AttributeValue::String(model.to_string()),
        );
        if let Ok(span) = self
            .start_session_span(format!("chat {model}"), attributes)
            .await
        {
            let content_attributes = {
                let mut state = lock_state(&self.lifecycle);
                content::api_start_attributes(self.capture, context, &mut state)
            };
            if !content_attributes.is_empty() {
                span.span().set_attributes(content_attributes);
            }
            lock_state(&self.lifecycle)
                .open_models
                .push_back(OpenModelCall { span });
        }
    }

    /// 模型请求收到最终 assistant 消息时收尾队首模型 span。
    pub async fn finish_api_call(&self, record: &ApiCallRecord) {
        self.finish_api_call_with_assistant(record, None).await;
    }

    /// 收尾队首模型 span，并在捕获开启时写入输出消息。
    pub async fn finish_api_call_with_assistant(
        &self,
        record: &ApiCallRecord,
        assistant: Option<&AssistantMessage>,
    ) {
        self.record_api_log(record);
        let open = lock_state(&self.lifecycle).open_models.pop_front();
        self.record_api_metrics(record);
        let mut attributes = api_call_attributes(record);
        if let Some(assistant) = assistant {
            attributes.extend(content::api_output_attributes(self.capture, assistant));
        }
        let error_message = record
            .error_message
            .as_deref()
            .map(|message| error_class::sanitize_error_message(&self.capture, message))
            .unwrap_or_else(|| "provider call failed".to_string());
        if let Some(open) = open {
            open.span.span().set_attributes(attributes);
            match &record.error_type {
                Some(error_type) => {
                    open.span
                        .finish_with_error(error_type, &error_message)
                        .await
                }
                None => open.span.finish().await,
            }
            return;
        }
        let end_ms = epoch_ms_now();
        let window = time_window(end_ms - record.duration_ms.max(0.0), end_ms);
        in_time_window(Some(window), async {
            let span = self
                .start_session_span(format!("chat {}", record.model), attributes)
                .await;
            if let Ok(span) = span {
                match &record.error_type {
                    Some(error_type) => span.finish_with_error(error_type, &error_message).await,
                    None => span.finish().await,
                }
            }
        })
        .await;
    }

    /// 工具开始执行时按 `tool_call_id` 建 `execute_tool` span 并登记 TRACEPARENT 上下文。
    pub async fn begin_tool_call(&self, tool_call_id: &str, tool_name: &str) {
        self.begin_tool_call_with_args(tool_call_id, tool_name, None)
            .await;
    }

    /// 工具开始执行时建 span，并在捕获开启时写入调用参数。
    pub async fn begin_tool_call_with_args(
        &self,
        tool_call_id: &str,
        tool_name: &str,
        args: Option<&Value>,
    ) {
        let mut attributes = tool_initial_attributes(tool_name, tool_call_id);
        if let Some(args) = args {
            attributes.extend(content::tool_arguments_attributes(self.capture, args));
        }
        let span = self
            .start_session_span(format!("execute_tool {tool_name}"), attributes)
            .await;
        if let Ok(span) = span {
            let replaced = {
                let mut state = lock_state(&self.lifecycle);
                if let Some(context) = span_w3c_context(span.span().as_ref()) {
                    state
                        .tool_trace_contexts
                        .insert(tool_call_id.to_string(), context);
                }
                state.open_tools.insert(tool_call_id.to_string(), span)
            };
            if let Some(old) = replaced {
                old.finish_interrupted().await;
            }
        }
    }

    /// 工具执行结束时按 `tool_call_id` 找到对应 span，写入终态并收尾。
    pub async fn finish_tool_call(&self, record: &ToolCallRecord) {
        self.finish_tool_call_with_result(record, None).await;
    }

    /// 工具执行结束时写入结果（失败也写），并收尾对应 span。
    pub async fn finish_tool_call_with_result(
        &self,
        record: &ToolCallRecord,
        result: Option<&Value>,
    ) {
        let kind = names::tool_kind(&record.tool_name).to_string();
        self.record_tool_metrics(record, &kind);
        let open = {
            let mut state = lock_state(&self.lifecycle);
            state.tool_trace_contexts.remove(&record.tool_call_id);
            state.open_tools.remove(&record.tool_call_id)
        };
        let mut attributes = tool_call_attributes(record, &kind);
        if let Some(result) = result {
            attributes.extend(content::tool_result_attributes(self.capture, result));
        }
        if let Some(span) = open {
            span.span().set_attributes(attributes);
            match &record.error_type {
                Some(error_type) => {
                    span.finish_with_error(error_type, "tool execution failed")
                        .await
                }
                None => span.finish().await,
            }
            return;
        }
        let end_ms = epoch_ms_now();
        let window = time_window(end_ms - record.duration_ms.max(0.0), end_ms);
        in_time_window(Some(window), async {
            let span = self
                .start_session_span(format!("execute_tool {}", record.tool_name), attributes)
                .await;
            if let Ok(span) = span {
                match &record.error_type {
                    Some(error_type) => {
                        span.finish_with_error(error_type, "tool execution failed")
                            .await
                    }
                    None => span.finish().await,
                }
            }
        })
        .await;
    }

    /// 收尾所有尚未结束的模型/工具 span 并标记中断（run 取消或异常退出时调用）。
    pub async fn interrupt_open_spans(&self) {
        let (models, tools) = {
            let mut state = lock_state(&self.lifecycle);
            state.tool_trace_contexts.clear();
            (
                state
                    .open_models
                    .drain(..)
                    .map(|open| open.span)
                    .collect::<Vec<_>>(),
                state
                    .open_tools
                    .drain()
                    .map(|(_, span)| span)
                    .collect::<Vec<_>>(),
            )
        };
        for span in models.into_iter().chain(tools) {
            span.finish_interrupted().await;
        }
    }

    pub(crate) fn tool_trace_context(&self) -> Option<TraceContext> {
        let scope = crate::agent_loop::ToolExecutionScope::current()?;
        lock_state(&self.lifecycle)
            .tool_trace_contexts
            .get(scope.tool_call_id())
            .cloned()
    }

    pub(crate) fn clear_open_state(&self) {
        let mut state = lock_state(&self.lifecycle);
        state.tool_trace_contexts.clear();
    }

    pub async fn record_compaction_between(
        &self,
        record: &CompactionRecord,
        start_ms: f64,
        end_ms: f64,
    ) -> Result<(), kiana_telemetry::TelemetryError> {
        let window = time_window(start_ms, end_ms);
        in_time_window(Some(window), async {
            let span = self
                .start_session_span(
                    "kiana.session.compaction".to_string(),
                    self.compaction_attributes(record),
                )
                .await?;
            span.finish().await;
            Ok(())
        })
        .await
    }

    pub async fn record_hook_run_between(
        &self,
        record: &HookRunRecord,
        start_ms: f64,
        end_ms: f64,
    ) -> Result<(), kiana_telemetry::TelemetryError> {
        let window = time_window(start_ms, end_ms);
        in_time_window(Some(window), async {
            let span = self
                .start_session_span("kiana.hook.run".to_string(), self.hook_attributes(record))
                .await?;
            span.finish().await;
            Ok(())
        })
        .await
    }

    pub async fn record_startup_phase_between(
        &self,
        phase: &str,
        start_ms: f64,
        end_ms: f64,
    ) -> Result<(), kiana_telemetry::TelemetryError> {
        let window = time_window(start_ms, end_ms);
        in_time_window(Some(window), async {
            let span = self
                .start_session_span(
                    format!("kiana.session.startup {phase}"),
                    self.startup_attributes(phase, end_ms - start_ms),
                )
                .await?;
            span.finish().await;
            Ok(())
        })
        .await
    }
}
