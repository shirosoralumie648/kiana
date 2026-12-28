use super::*;

/// [`AgentEvent`] → [`AgentSessionEvent`]。
pub fn session_event_from_agent_event(event: &AgentEvent) -> Option<AgentSessionEvent> {
    session_event_from_agent_event_inner(event, None)
}

/// 事件转换时对 `MessageEnd` 消息的替换包装；单独成类型是为了让调用方显式写出
/// “这个消息已被扩展替换”的意图（见 `session_event_from_agent_event_with_message`）。
pub enum ReplacementMessage {
    Replace(AgentMessage),
}

/// [`session_event_from_agent_event`] 的带替换版本；`message_replacement` 只用于
/// `MessageEnd`（扩展 `message_end` 的替换消息）。
pub fn session_event_from_agent_event_with_message(
    event: &AgentEvent,
    replacement: ReplacementMessage,
) -> Option<AgentSessionEvent> {
    match replacement {
        ReplacementMessage::Replace(message) => {
            session_event_from_agent_event_inner(event, Some(message))
        }
    }
}

/// [`AgentEvent`] → [`AgentSessionEvent`] 的逐变体映射；`AgentEnd` 返回 `None`
/// （公开侧由 `handle_agent_event` 附加 `will_retry` 后单独构造）。
fn session_event_from_agent_event_inner(
    event: &AgentEvent,
    message_replacement: Option<AgentMessage>,
) -> Option<AgentSessionEvent> {
    match event {
        AgentEvent::AgentStart => Some(AgentSessionEvent::AgentStart),
        AgentEvent::AgentEnd { .. } => None,
        AgentEvent::TurnStart => Some(AgentSessionEvent::TurnStart),
        AgentEvent::TurnEnd {
            message,
            tool_results,
        } => Some(AgentSessionEvent::TurnEnd {
            message: message.clone(),
            tool_results: tool_results.clone(),
        }),
        AgentEvent::MessageStart { message } => Some(AgentSessionEvent::MessageStart {
            message: message.clone(),
        }),
        AgentEvent::MessageUpdate {
            assistant_message_event,
            message,
        } => Some(AgentSessionEvent::MessageUpdate {
            assistant_message_event: assistant_message_event.clone(),
            message: message.clone(),
        }),
        AgentEvent::MessageEnd { message } => Some(AgentSessionEvent::MessageEnd {
            message: message_replacement.unwrap_or_else(|| message.clone()),
        }),
        AgentEvent::ToolExecutionStart {
            tool_call_id,
            tool_name,
            args,
        } => Some(AgentSessionEvent::ToolExecutionStart {
            tool_call_id: tool_call_id.clone(),
            tool_name: tool_name.clone(),
            args: args.clone(),
            parent_tool_call_id: None,
        }),
        AgentEvent::ToolExecutionUpdate {
            tool_call_id,
            tool_name,
            args,
            partial_result,
        } => Some(AgentSessionEvent::ToolExecutionUpdate {
            tool_call_id: tool_call_id.clone(),
            tool_name: tool_name.clone(),
            args: args.clone(),
            partial_result: partial_result.clone(),
            parent_tool_call_id: None,
        }),
        AgentEvent::ToolExecutionEnd {
            tool_call_id,
            tool_name,
            result,
            is_error,
            duration_ms,
        } => Some(AgentSessionEvent::ToolExecutionEnd {
            tool_call_id: tool_call_id.clone(),
            tool_name: tool_name.clone(),
            result: result.clone(),
            is_error: *is_error,
            duration_ms: *duration_ms,
            parent_tool_call_id: None,
        }),
    }
}

/// 把回答空间不足（或压缩后仍放不下）转成流入口会直接返回的 `AiError`。
///
/// `input_overflow` 区分“输入本身超过预检”与“输入放得下但留给回答的空间不足”，只影响
/// 错误名；`compaction_enabled`/`compaction_attempted` 用于说明是否尝试过压缩。
pub fn answer_room_error(
    room: &kiana_session_core::compaction::AnswerRoomEstimate,
    input_overflow: bool,
    compaction_enabled: bool,
    compaction_attempted: bool,
) -> kiana_ai::AiError {
    let name = if input_overflow {
        "ContextWindowExceeded"
    } else {
        "AnswerRoomInsufficient"
    };
    kiana_ai::AiError::new(
        kiana_ai::AiErrorKind::Request,
        room.explanation(compaction_enabled, compaction_attempted),
    )
    .with_name(name)
    .with_detail(serde_json::to_value(room).unwrap_or(serde_json::Value::Null))
}

/// 扩展注册失败时按 TS 的同步抛出语义中断动作。
///
/// `kiana-ext-api` 的 provider 动作签名返回 `()`（冻结契约）；`kiana-extensions` 的 runner 把
/// 注入的 Rust 闭包装进 `catch_item`，panic 的 payload 会经 `PROVIDER_ACTION_ERROR`
/// 变成扩展调用点的同步 JS 异常（见 `runner/mod.rs#bind_core`）。
pub fn throw_provider_error(error: impl std::fmt::Display) -> ! {
    panic!("{error}");
}
