//! Stable reasons for assistant completion, interruption, and failure.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{EventContext, unknown_tag};

event_union! {
    /// Assistant message events used inside the existing `message_update` envelope.
    AssistantStreamEvent, unknown_assistant, "super::AssistantStreamEvent", "unknown_assistant::serialize", "unknown_assistant::schema" {
        /// Marks the start of the assistant message stream.
        Start = "start" {},
        /// Marks the start of a text block in an assistant message.
        TextStart = "text_start" {
            /// Zero-based index of the text block in the message content.
            content_index: usize,
        },
        /// Appends text to an assistant message content block.
        TextDelta = "text_delta" {
            /// Zero-based index of the text block in the message content.
            content_index: usize,
            /// Newly received assistant text to append.
            delta: String,
        },
        /// Reports the completed text block in an assistant message.
        TextEnd = "text_end" {
            /// Zero-based index of the text block in the message content.
            content_index: usize,
            /// Full text of the completed block.
            content: String,
        },
        /// Marks the start of a thinking block in an assistant message.
        ThinkingStart = "thinking_start" {
            /// Zero-based index of the thinking block in the message content.
            content_index: usize,
        },
        /// Appends thinking text to an assistant message content block.
        ThinkingDelta = "thinking_delta" {
            /// Zero-based index of the thinking block in the message content.
            content_index: usize,
            /// Newly received thinking text to append.
            delta: String,
        },
        /// Reports the completed thinking block in an assistant message.
        ThinkingEnd = "thinking_end" {
            /// Zero-based index of the thinking block in the message content.
            content_index: usize,
            /// Full text of the completed block.
            content: String,
        },
        /// Marks the start of a tool call in an assistant message.
        ToolCallStart = "toolcall_start" {
            /// Zero-based index of the tool call in the message content.
            content_index: usize,
            /// Identifier assigned to the tool call.
            id: String,
            /// Name of the tool.
            tool_name: String,
        },
        /// Appends an argument fragment to an assistant message tool call.
        ToolCallDelta = "toolcall_delta" {
            /// Zero-based index of the tool call in the message content.
            content_index: usize,
            /// Newly received fragment of the tool arguments JSON.
            delta: String,
        },
        /// Reports the completed tool call in an assistant message.
        ToolCallEnd = "toolcall_end" {
            /// Zero-based index of the tool call in the message content.
            content_index: usize,
            /// Completed tool call, including the parsed arguments.
            tool_call: Value,
        },
        /// Reports a completed assistant message.
        Done = "done" {
            /// Reason the assistant message stream completed.
            reason: AssistantDoneReason,
            /// Final assistant message.
            message: Value,
        },
        /// Reports an assistant stream failure or interruption.
        Error = "error" {
            /// Reason the assistant message stream failed.
            reason: AssistantErrorReason,
            /// Final assistant message with provider error details, when available.
            error: Value,
        },
    }
}

/// Reasons for successful completion of an assistant message stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AssistantDoneReason {
    /// The model completed the message.
    Stop,
    /// The model reached its output length limit.
    Length,
    /// The model requested a tool call.
    ToolUse,
    /// The provider deferred the final response.
    Deferred,
}

/// Reasons for unsuccessful completion of an assistant message stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssistantErrorReason {
    /// The caller canceled the stream.
    Aborted,
    /// Processing the request failed.
    Error,
}
