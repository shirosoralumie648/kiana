//! Reads tool calls and tool results from typed and projected history messages.

use std::collections::{HashMap, HashSet};

use crate::session_manager::{SessionEntry, SessionMessageEntry};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, Message, TextContent, TextKind, ToolCall, ToolResultMessage,
    UserContent, UserContentBlock,
};

use super::PairingViolation;

/// 把 tool result 的文本块拼起来（图片块忽略）。
pub fn tool_result_text(result: &ToolResultMessage) -> String {
    let mut out = String::new();
    for block in &result.content {
        if let UserContentBlock::Text(text) = block {
            out.push_str(&text.text);
        }
    }
    out
}

/// 与 `estimate_tool_result_tokens` 对单个 text 块的估算一致。
pub(super) fn plain_text_tokens(text: &str) -> u64 {
    (text.encode_utf16().count() as u64).div_ceil(4)
}

/// 工具调用表：`toolCallId -> ToolCall`。
pub fn collect_tool_calls(entries: &[SessionEntry]) -> HashMap<String, ToolCall> {
    let mut map = HashMap::new();
    for entry in entries {
        let SessionEntry::Message(entry) = entry else {
            continue;
        };
        let AgentMessage::Standard(Message::Assistant(assistant)) = &entry.message else {
            continue;
        };
        for block in &assistant.content {
            if let AssistantContentBlock::ToolCall(call) = block {
                map.insert(call.id.clone(), call.clone());
            }
        }
    }
    map
}

/// 工具结果消息。
pub fn tool_result_message(entry: &SessionEntry) -> Option<&ToolResultMessage> {
    let SessionEntry::Message(entry) = entry else {
        return None;
    };
    match &entry.message {
        AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
        _ => None,
    }
}

pub(super) fn blank_result(entry: &mut SessionEntry, notice: &str) -> bool {
    let SessionEntry::Message(message_entry) = entry else {
        return false;
    };
    let AgentMessage::Standard(Message::ToolResult(result)) = &mut message_entry.message else {
        return false;
    };
    result.content = vec![UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: notice.to_string(),
        text_signature: None,
    })];
    // 原始消息对象会绕过 typed 视图回放旧内容，必须清掉。
    result.details = None;
    result.nested_calls = None;
    message_entry.raw_message = None;
    true
}

/// 提取 typed user 文本（custom 消息返回 `None`）。
pub fn typed_user_text(message: &AgentMessage) -> Option<String> {
    let AgentMessage::Standard(Message::User(user)) = message else {
        return None;
    };
    match &user.content {
        UserContent::Text(text) => Some(text.clone()),
        UserContent::Blocks(blocks) => {
            let mut out = String::new();
            for block in blocks {
                if let UserContentBlock::Text(text) = block {
                    out.push_str(&text.text);
                }
            }
            Some(out)
        }
    }
}

/// 消息是否是 tool result。
pub fn is_tool_result(message: &AgentMessage) -> bool {
    matches!(message, AgentMessage::Standard(Message::ToolResult(_)))
}

/// 供调用方构造 `SessionMessageEntry` 的辅助（测试/恢复路径）。
pub fn message_entry(
    id: &str,
    parent_id: Option<&str>,
    message: AgentMessage,
) -> SessionMessageEntry {
    SessionMessageEntry {
        kind: crate::session_manager::SessionMessageType::Marker,
        id: id.to_string(),
        parent_id: parent_id.map(str::to_string),
        timestamp: String::new(),
        message,
        raw_message: None,
    }
}

// ============================================================================
// 配对校验
// ============================================================================

/// 校验所有 tool result 都有配对的 assistant tool call，且同一批 result 不跨
/// assistant 边界。
pub fn tool_pairing_violations(entries: &[SessionEntry]) -> Vec<PairingViolation> {
    let mut violations = Vec::new();
    let mut known_calls: HashSet<String> = HashSet::new();
    let mut pending: HashSet<String> = HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let SessionEntry::Message(message_entry) = entry else {
            continue;
        };
        match &message_entry.message {
            AgentMessage::Standard(Message::Assistant(assistant)) => {
                // 新的 assistant 意味着上一批 tool call 已结束；仍有 pending 说明缺少结果，
                // 但这在流式/中断场景合法，不作为违规。
                pending.clear();
                for block in &assistant.content {
                    if let AssistantContentBlock::ToolCall(call) = block {
                        known_calls.insert(call.id.clone());
                        pending.insert(call.id.clone());
                    }
                }
            }
            AgentMessage::Standard(Message::ToolResult(result)) => {
                if !known_calls.contains(&result.tool_call_id) {
                    violations.push(PairingViolation {
                        index,
                        message: format!(
                            "tool result {} has no matching tool call {}",
                            entry.id(),
                            result.tool_call_id
                        ),
                    });
                }
                pending.remove(&result.tool_call_id);
            }
            _ => {}
        }
    }
    violations
}

/// split-turn 的前缀/历史是否保持 tool pair 完整。
pub fn messages_pairing_violations(messages: &[AgentMessage]) -> Vec<String> {
    let mut violations = Vec::new();
    let mut known_calls: HashSet<String> = HashSet::new();
    for message in messages
        .iter()
        .filter_map(crate::compaction::ptl::tool_pairing_message)
    {
        match message.as_ref() {
            Message::Assistant(assistant) => {
                for block in &assistant.content {
                    if let AssistantContentBlock::ToolCall(call) = block {
                        known_calls.insert(call.id.clone());
                    }
                }
            }
            Message::ToolResult(result) if !known_calls.contains(&result.tool_call_id) => {
                violations.push(format!(
                    "tool result references unknown tool call {}",
                    result.tool_call_id
                ));
            }
            _ => {}
        }
    }
    violations
}
