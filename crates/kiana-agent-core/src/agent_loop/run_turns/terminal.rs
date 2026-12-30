//! Extract tool calls from the completed model response.

use crate::types::AgentToolCall;
use kiana_ai::types::{AssistantContentBlock, AssistantMessage};

pub(super) fn tool_calls(message: &AssistantMessage) -> Vec<AgentToolCall> {
    message
        .content
        .iter()
        .filter_map(|content| match content {
            AssistantContentBlock::ToolCall(call) => Some(call.clone()),
            _ => None,
        })
        .collect()
}
