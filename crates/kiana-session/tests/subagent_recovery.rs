//! W-05：子代理恢复时的 tool_call/tool_result 配对修复。
//!
//! 崩溃可能留下悬空 toolCall；恢复运行时必须给每个悬空调用补一条失败结果，并丢弃
//! 孤儿 toolResult，否则 provider 会拒绝整个请求。修复只作用于本次运行的初始状态，
//! 不写回 transcript。

use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, faux_assistant_message};
use kiana_ai::types::{
    AssistantContentBlock, JsonObject, Message, StopReason, TextContent, TextKind, ToolCall,
    ToolCallKind, ToolResultMessage, ToolResultRole, UserContentBlock,
};
use kiana_session::subagent::runner::repaired_initial_messages;

fn assistant_with_calls(calls: &[(&str, &str)]) -> AgentMessage {
    let mut message = faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    );
    message.content = calls
        .iter()
        .map(|(id, name)| {
            AssistantContentBlock::ToolCall(ToolCall {
                kind_tool_call: ToolCallKind::ToolCall,
                id: (*id).to_string(),
                name: (*name).to_string(),
                arguments: JsonObject::new(),
                thought_signature: None,
                namespace: None,
                arguments_error: None,
            })
        })
        .collect();
    AgentMessage::Standard(Message::Assistant(message))
}

fn tool_result(call_id: &str, tool_name: &str, is_error: bool) -> AgentMessage {
    AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
        role: ToolResultRole::ToolResult,
        tool_call_id: call_id.to_string(),
        tool_name: tool_name.to_string(),
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: if is_error { "failed" } else { "ok" }.to_string(),
            text_signature: None,
        })],
        details: None,
        usage: None,
        nested_calls: None,
        is_error,
        timestamp: 2,
        duration_ms: None,
    }))
}

fn pairs(messages: &[AgentMessage]) -> Vec<(String, bool, bool)> {
    // (tool_call_id, is_error, is_synthetic)
    messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(Message::ToolResult(result)) => Some((
                result.tool_call_id.clone(),
                result.is_error,
                result
                    .content
                    .iter()
                    .any(|block| matches!(block, UserContentBlock::Text(text) if text.text.contains("interrupted before it completed"))),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn dangling_tool_calls_get_synthetic_error_results() {
    let messages = vec![
        assistant_with_calls(&[("call-1", "bash"), ("call-2", "read")]),
        tool_result("call-1", "bash", false),
    ];
    let repaired = repaired_initial_messages(messages);
    let results = pairs(&repaired);
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[0], ("call-1".to_string(), false, false));
    assert_eq!(results[1], ("call-2".to_string(), true, true));
}

#[test]
fn orphan_tool_results_are_dropped() {
    let messages = vec![
        assistant_with_calls(&[("call-1", "bash")]),
        tool_result("call-1", "bash", false),
        tool_result("call-ghost", "bash", false),
    ];
    let repaired = repaired_initial_messages(messages);
    let results = pairs(&repaired);
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!(results[0].0, "call-1");
}

#[test]
fn complete_pairs_are_left_untouched() {
    let messages = vec![
        assistant_with_calls(&[("call-1", "bash")]),
        tool_result("call-1", "bash", false),
    ];
    let repaired = repaired_initial_messages(messages.clone());
    assert_eq!(repaired, messages);
}
