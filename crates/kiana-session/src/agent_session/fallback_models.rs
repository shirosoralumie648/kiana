//! Adapt provider fallback messages to the session transcript representation.

use kiana_agent_core::types::AgentMessage;
use kiana_ai::fallback_models;
use serde_json::Value;

pub use fallback_models::{MAX_OVERLOADED_ATTEMPTS, is_overload_error};

/// Remove provider-bound blocks from assistant messages in a request copy.
pub fn strip_signature_blocks(messages: &mut [AgentMessage]) -> usize {
    messages.iter_mut().map(strip_message).sum()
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
