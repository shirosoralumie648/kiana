//! 会话事件流到遥测（span、turn 计时、模型/工具调用收尾）的桥接。

use kiana_ai::types::AssistantMessageEvent;

use super::*;
use kiana_agent_core::run_collector::{tool_status_error_type, tool_status_from_event};

impl Core {
    pub(super) async fn observe_run_telemetry_impl(&self, event: &AgentEvent) {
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
            AgentEvent::AgentEnd { .. } => self.observe_agent_end_telemetry().await,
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
        let is_error = assistant.stop_reason == StopReason::Error;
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
                    error_type: is_error.then(|| {
                        assistant
                            .error_message
                            .clone()
                            .unwrap_or_else(|| "provider_error".to_string())
                    }),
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

    async fn observe_agent_end_telemetry(&self) {
        self.telemetry.interrupt_open_spans().await;
        let agent_run_span = lock(&self.agent_run_span).take();
        if let Some(span) = agent_run_span {
            span.finish().await;
        }
        self.telemetry.end_agent_run();
    }
}
