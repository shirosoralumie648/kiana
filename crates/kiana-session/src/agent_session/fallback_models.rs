//! Adapt provider fallback messages to the session transcript representation.

use kiana_agent_core::types::AgentMessage;
use kiana_ai::fallback_models;
use kiana_ai::types::{AssistantContentBlock, Message};
use serde_json::Value;

pub use fallback_models::{MAX_OVERLOADED_ATTEMPTS, is_overload_error};

/// Remove provider-bound blocks from assistant messages in a request copy.
pub fn strip_signature_blocks(messages: &mut [AgentMessage]) -> usize {
    messages.iter_mut().map(strip_message).sum()
}

/// 截断或回退历史后，清掉 provider 绑定的思考块和回放签名。
///
/// 压缩前缀和撤销分支都会把旧的 assistant 消息拼进新的上下文；旧的
/// thinking 块、`text_signature`、`thought_signature` 在截断后的前缀里
/// 不再保证有效，提前剥离比等接口返回 400 再重试更稳。
pub(super) fn strip_replay_signatures(messages: &mut [AgentMessage]) -> usize {
    messages.iter_mut().map(strip_replay_message).sum()
}

pub(super) fn strip_replay_message(message: &mut AgentMessage) -> usize {
    if let AgentMessage::Standard(Message::Assistant(assistant)) = message {
        let original = assistant.content.len();
        assistant
            .content
            .retain(|block| !matches!(block, AssistantContentBlock::Thinking(_)));
        let mut removed = original - assistant.content.len();
        for block in &mut assistant.content {
            match block {
                AssistantContentBlock::Text(text) => {
                    if text.text_signature.take().is_some() {
                        removed += 1;
                    }
                }
                AssistantContentBlock::ToolCall(call) => {
                    if call.thought_signature.take().is_some() {
                        removed += 1;
                    }
                }
                _ => {}
            }
        }
        return removed;
    }
    if let AgentMessage::Custom(message) = message
        && message.get("role").and_then(Value::as_str) == Some("assistant")
        && let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut)
    {
        let original = blocks.len();
        blocks.retain(|block| {
            !matches!(
                block.get("type").and_then(Value::as_str),
                Some("thinking" | "redacted_thinking" | "connector_text")
            )
        });
        let mut removed = original - blocks.len();
        for block in blocks.iter_mut() {
            if let Some(object) = block.as_object_mut() {
                for key in ["signature", "thought_signature"] {
                    if object.remove(key).is_some() {
                        removed += 1;
                    }
                }
            }
        }
        return removed;
    }
    0
}

fn strip_message(message: &mut AgentMessage) -> usize {
    if let AgentMessage::Standard(message) = message {
        return fallback_models::strip_signature_blocks(std::slice::from_mut(message));
    }
    // Legacy transcripts can contain raw provider-native assistant blocks.
    if let AgentMessage::Custom(message) = message
        && message.get("role").and_then(Value::as_str) == Some("assistant")
        && let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut)
    {
        let original = blocks.len();
        blocks.retain(|block| {
            !matches!(
                block.get("type").and_then(Value::as_str),
                Some("thinking" | "redacted_thinking" | "connector_text")
            )
        });
        return original - blocks.len();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::{AssistantMessage, TextContent, ThinkingContent};

    #[test]
    fn replay_signature_strip_removes_thinking_and_text_signatures() {
        let mut messages = vec![AgentMessage::Standard(Message::Assistant(
            AssistantMessage {
                content: vec![
                    AssistantContentBlock::Thinking(ThinkingContent {
                        thinking: "private".into(),
                        thinking_signature: Some("thinking-signature".into()),
                        ..Default::default()
                    }),
                    AssistantContentBlock::Text(TextContent {
                        text: "answer".into(),
                        text_signature: Some("text-signature".into()),
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            },
        ))];
        assert_eq!(strip_replay_signatures(&mut messages), 2);
        let AgentMessage::Standard(Message::Assistant(assistant)) = &messages[0] else {
            panic!("expected standard assistant message");
        };
        assert_eq!(assistant.content.len(), 1);
        let AssistantContentBlock::Text(text) = &assistant.content[0] else {
            panic!("expected text block");
        };
        assert_eq!(text.text_signature, None);
    }
}
