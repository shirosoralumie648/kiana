//! Compare cached messages before allocating their serialized JSON.

use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, NestedToolCalls, SystemMessage, Tool,
    ToolCall, ToolResultMessage, UserMessage,
};
use kiana_json::js_object::equal_in_insertion_order;
use serde::Serialize;

pub(super) fn same_message(left: &Message, right: &Message) -> bool {
    match (left, right) {
        (Message::System(left), Message::System(right)) => same_system(left, right),
        (Message::User(left), Message::User(right)) => same_user(left, right),
        (Message::Assistant(left), Message::Assistant(right)) => same_assistant(left, right),
        (Message::ToolResult(left), Message::ToolResult(right)) => same_result(left, right),
        _ => false,
    }
}

// List fields exhaustively so a new wire field has to be considered here.
// For fields with arbitrary JSON, ordinary PartialEq would miss object order.
fn same_system(left: &SystemMessage, right: &SystemMessage) -> bool {
    let SystemMessage {
        role,
        content,
        sections,
        tools_added,
        tools_removed,
        timestamp,
    } = left;
    role == &right.role
        && timestamp == &right.timestamp
        && content == &right.content
        && tools_removed == &right.tools_removed
        && same_optional(sections, &right.sections, |left, right| {
            left.iter().eq(right)
        })
        && same_optional(tools_added, &right.tools_added, |left, right| {
            same_slice(left, right, same_tool)
        })
}

fn same_tool(left: &Tool, right: &Tool) -> bool {
    let Tool {
        name,
        description,
        parameters,
        constrained_sampling,
    } = left;
    name == &right.name
        && description == &right.description
        && equal_in_insertion_order(parameters, &right.parameters)
        && same_optional(
            constrained_sampling,
            &right.constrained_sampling,
            same_serialized,
        )
}

fn same_user(left: &UserMessage, right: &UserMessage) -> bool {
    let UserMessage {
        role,
        content,
        timestamp,
    } = left;
    role == &right.role && timestamp == &right.timestamp && content == &right.content
}

fn same_assistant(left: &AssistantMessage, right: &AssistantMessage) -> bool {
    let AssistantMessage {
        role,
        content,
        api,
        provider,
        model,
        response_model,
        response_id,
        provider_thinking_level,
        thinking_level,
        diagnostics,
        usage,
        stop_reason,
        deferred,
        error_message,
        raw_stop_reason,
        end_turn,
        timestamp,
        duration_ms,
    } = left;
    role == &right.role
        && timestamp == &right.timestamp
        && duration_ms == &right.duration_ms
        && api == &right.api
        && provider == &right.provider
        && model == &right.model
        && response_model == &right.response_model
        && response_id == &right.response_id
        && provider_thinking_level == &right.provider_thinking_level
        && thinking_level == &right.thinking_level
        && usage == &right.usage
        && stop_reason == &right.stop_reason
        && error_message == &right.error_message
        && raw_stop_reason == &right.raw_stop_reason
        && end_turn == &right.end_turn
        && same_slice(content, &right.content, same_assistant_block)
        && same_optional(diagnostics, &right.diagnostics, same_serialized)
        && same_optional(deferred, &right.deferred, same_serialized)
}

fn same_assistant_block(left: &AssistantContentBlock, right: &AssistantContentBlock) -> bool {
    match (left, right) {
        (AssistantContentBlock::Text(left), AssistantContentBlock::Text(right)) => left == right,
        (AssistantContentBlock::Thinking(left), AssistantContentBlock::Thinking(right)) => {
            left == right
        }
        (AssistantContentBlock::ToolCall(left), AssistantContentBlock::ToolCall(right)) => {
            same_call(left, right)
        }
        // Provider search blocks can carry open-ended JSON.
        _ => same_serialized(left, right),
    }
}

fn same_call(left: &ToolCall, right: &ToolCall) -> bool {
    let ToolCall {
        kind_tool_call,
        id,
        name,
        arguments,
        thought_signature,
        namespace,
        arguments_error,
    } = left;
    kind_tool_call == &right.kind_tool_call
        && id == &right.id
        && name == &right.name
        && thought_signature == &right.thought_signature
        && namespace == &right.namespace
        && arguments_error == &right.arguments_error
        && arguments.len() == right.arguments.len()
        && arguments.iter().zip(&right.arguments).all(
            |((left_key, left_value), (right_key, right_value))| {
                left_key == right_key && equal_in_insertion_order(left_value, right_value)
            },
        )
}

fn same_result(left: &ToolResultMessage, right: &ToolResultMessage) -> bool {
    let ToolResultMessage {
        role,
        tool_call_id,
        tool_name,
        content,
        details,
        usage,
        nested_calls,
        is_error,
        timestamp,
        duration_ms,
    } = left;
    role == &right.role
        && timestamp == &right.timestamp
        && duration_ms == &right.duration_ms
        && tool_call_id == &right.tool_call_id
        && tool_name == &right.tool_name
        && content == &right.content
        && usage == &right.usage
        && is_error == &right.is_error
        && same_optional(details, &right.details, equal_in_insertion_order)
        && same_optional(nested_calls, &right.nested_calls, same_nested_calls)
}

fn same_nested_calls(left: &NestedToolCalls, right: &NestedToolCalls) -> bool {
    let NestedToolCalls { calls, complete } = left;
    complete == &right.complete && same_slice(calls, &right.calls, equal_in_insertion_order)
}

fn same_optional<T>(
    left: &Option<T>,
    right: &Option<T>,
    same: impl FnOnce(&T, &T) -> bool,
) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => same(left, right),
        (None, None) => true,
        _ => false,
    }
}

fn same_slice<T>(left: &[T], right: &[T], same: impl Fn(&T, &T) -> bool) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| same(left, right))
}

fn same_serialized<T: Serialize>(left: &T, right: &T) -> bool {
    let (Ok(left), Ok(right)) = (serde_json::to_value(left), serde_json::to_value(right)) else {
        return false;
    };
    equal_in_insertion_order(&left, &right)
}
