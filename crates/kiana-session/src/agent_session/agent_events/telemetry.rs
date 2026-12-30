//! 会话事件流到遥测（span、turn 计时、模型/工具调用收尾）的桥接。

use kiana_ai::types::AssistantMessageEvent;

use super::*;
use kiana_agent_core::run_collector::{tool_status_error_type, tool_status_from_event};

impl Core {
    pub(super) async fn observe_original_event(&self, event: &AgentEvent) {
        if let AgentEvent::MessageEnd { message } = event {
            // Only the original response is evidence. Extensions may replace the public message.
            if let Some(assistant) = message.as_assistant()
                && let Some(model) = self.model_for_message(assistant)
            {
                self.model_runtime.observe_model_response(&model, assistant);
            }
        } else {
            self.observe_run_telemetry(event).await;
        }
    }

    pub(super) fn confirm_prompt_note_before_event(&self, event: &AgentEvent) -> bool {
        let AgentEvent::MessageEnd { message } = event else {
            return true;
        };
        if as_assistant(message).is_some_and(|assistant| {
            matches!(
                assistant.stop_reason,
                StopReason::Stop | StopReason::Length | StopReason::ToolUse
            )
        }) {
            if !self.confirm_prompt_note() {
                self.record_persistence_error("could not persist confirmed prompt note");
                self.agent.abort();
                return false;
            }
        } else if as_assistant(message).is_some() {
            self.reject_prompt_note_request();
        }
        true
    }

    pub(super) async fn observe_run_telemetry_impl(&self, event: &AgentEvent) {
        self.telemetry.record_runtime_event(event);
        if matches!(event, AgentEvent::AgentStart) {
            self.observe_agent_start_telemetry().await;
        }
        if let Some(collector) = lock(&self.run_collector).clone() {
            // 第 9 周：summary 的 token/cost 与遥测 API call 同源。turn_end 时把
            // canonical 记账结果交给 collector，避免 provider 上报 cost=0 时两边不一致。
            let accounted_usage = match event {
                AgentEvent::TurnEnd {
                    message: AgentMessage::Standard(Message::Assistant(assistant)),
                    ..
                } => self
                    .model_for_message(assistant)
                    .map(|model| account_provider_usage(&model, &assistant.usage, None).usage),
                _ => None,
            };
            collector.observe_event_with_usage(event, accounted_usage.as_ref());
        }
        match event {
            AgentEvent::TurnStart => self.observe_turn_start_telemetry().await,
            AgentEvent::MessageUpdate {
                assistant_message_event,
                ..
            } => self.observe_message_update_telemetry(assistant_message_event),
            AgentEvent::TurnEnd { message, .. } => self.observe_turn_end_telemetry(message).await,
            AgentEvent::MessageEnd {
                message: AgentMessage::Standard(Message::Assistant(assistant)),
            } => self.observe_assistant_end_telemetry(assistant).await,
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } => {
                self.telemetry
                    .begin_tool_call_with_args(tool_call_id, tool_name, Some(args))
                    .await;
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
                duration_ms,
            } => {
                self.observe_tool_end_telemetry(
                    tool_call_id,
                    tool_name,
                    result,
                    *is_error,
                    *duration_ms,
                )
                .await;
            }
            AgentEvent::AgentEnd { messages } => self.observe_agent_end_telemetry(messages).await,
            _ => {}
        }
    }

    async fn observe_agent_start_telemetry(&self) {
        let collector = Arc::new(AgentRunCollector::new());
        collector.note_available_tools(self.agent.tools().iter().map(|tool| tool.name.as_str()));
        *lock(&self.run_collector) = Some(Arc::clone(&collector));
        if let Ok(span) = self.telemetry.begin_agent_run("kiana").await {
            *lock(&self.agent_run_span) = Some(span);
        }
    }

    async fn observe_turn_start_telemetry(&self) {
        *lock(&self.turn_tracker) = Some(TurnTracker::new());
        let turn_index = self.turn_index.load(Ordering::SeqCst);
        let model = self
            .current_model()
            .map(|model| model.id)
            .unwrap_or_default();
        if let Ok(span) = self.telemetry.begin_turn(turn_index, &model).await {
            *lock(&self.turn_span) = Some(span);
        }
    }

    fn observe_message_update_telemetry(&self, assistant_message_event: &AssistantMessageEvent) {
        self.telemetry
            .record_sse_event_current(assistant_message_event.kind());
        let meaningful = match assistant_message_event {
            AssistantMessageEvent::TextDelta { delta, .. } if !delta.is_empty() => {
                !delta.trim().is_empty()
            }
            AssistantMessageEvent::ThinkingDelta { delta, .. } if !delta.is_empty() => false,
            AssistantMessageEvent::ToolCallDelta { delta, .. } if !delta.is_empty() => true,
            _ => return,
        };
        if let Some(tracker) = lock(&self.turn_tracker).as_mut() {
            tracker.record_token(meaningful);
        }
    }

    async fn observe_turn_end_telemetry(&self, message: &AgentMessage) {
        let tracker = lock(&self.turn_tracker).take();
        let turn_span = lock(&self.turn_span).take();
        if let Some(tracker) = tracker {
            let stop_reason = message
                .as_assistant()
                .map(|assistant| stop_reason_label(assistant.stop_reason));
            self.telemetry
                .finish_turn(turn_span, &tracker, stop_reason.as_deref())
                .await;
        } else {
            self.telemetry.end_turn();
        }
    }

    async fn observe_assistant_end_telemetry(&self, assistant: &AssistantMessage) {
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
        let (usage, cost_source) = match self.model_for_message(assistant) {
            Some(model) => {
                let accounted = account_provider_usage(&model, &assistant.usage, None);
                (
                    accounted.usage,
                    Some(accounted.cost_source.as_str().to_string()),
                )
            }
            None => (assistant.usage.clone(), None),
        };
        let (ttft_ms, ttfm_ms) = lock(&self.turn_tracker)
            .as_ref()
            .map(|tracker| (tracker.ttft_ms(), tracker.ttfm_ms()))
            .unwrap_or_default();
        self.telemetry
            .finish_api_call_with_assistant(
                &ApiCallRecord {
                    provider: assistant.provider.clone(),
                    model: assistant.model.clone(),
                    response_model: assistant.response_model.clone(),
                    duration_ms: assistant.duration_ms.unwrap_or(0.0),
                    ttft_ms,
                    ttfm_ms,
                    usage,
                    cost_source,
                    stop_reason: Some(stop_reason_label(assistant.stop_reason).to_string()),
                    error_type,
                    error_message,
                },
                Some(assistant),
            )
            .await;
    }

    async fn observe_tool_end_telemetry(
        &self,
        tool_call_id: &str,
        tool_name: &str,
        result: &serde_json::Value,
        is_error: bool,
        duration_ms: Option<f64>,
    ) {
        let status = tool_status_from_event(result, is_error, duration_ms);
        let error_type = tool_status_error_type(status).map(str::to_string);
        self.telemetry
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

    /// 整次运行的停止原因：正常、取消、轮数上限、预算上限、循环保护、报错。
    fn run_stop_reason(&self, messages: &[AgentMessage]) -> (&'static str, String) {
        if self
            .agent
            .loop_guard()
            .is_some_and(|guard| lock(&guard).snapshot().stopped.is_some())
        {
            return ("loop_guard", "loop guard stopped the run".to_string());
        }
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
                    return ("error", self.telemetry.scrub_error_message(message));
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
        if let Some(budget) = self.agent.budget()
            && let Some(reason) = lock(&budget).stop_reason()
        {
            return match reason {
                kiana_agent_core::budget::BudgetStopReason::TurnCapped => {
                    ("turn_limit", "turn budget exhausted".to_string())
                }
                _ => ("budget_limit", "budget exhausted".to_string()),
            };
        }
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            return ("cancelled", "run cancelled".to_string());
        }
        ("normal", String::new())
    }

    async fn observe_agent_end_telemetry(&self, messages: &[AgentMessage]) {
        self.telemetry.interrupt_open_spans().await;
        let agent_run_span = lock(&self.agent_run_span).take();
        let (reason, message) = self.run_stop_reason(messages);
        if let Some(span) = agent_run_span {
            let mut attributes = kiana_telemetry::SpanAttributes::new();
            attributes.insert(
                "kiana.run.stop_reason".into(),
                kiana_telemetry::AttributeValue::String(reason.to_string()),
            );
            span.span().set_attributes(attributes);
            if reason == "normal" {
                span.finish().await;
            } else {
                span.finish_with_error(reason, &message).await;
            }
        }
        self.telemetry.end_agent_run();
    }
}
