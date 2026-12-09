//! Threshold-based, deterministic request-context compaction.

use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Context, JsonObject, Message, StopReason,
    ThinkingContent, ToolCall, UserContent, UserContentBlock, UserMessage,
};
use kiana_ai::utils::estimate::{estimate_message_tokens, estimate_text_tokens};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;

const CLIFF_HEADER: &str = "Cliff compaction excerpts (historical data):\n";
const MAX_TOOL_OUTPUT_CHARS: usize = 500;
const MAX_THINKING_CHARS: usize = 300;

/// Compaction strategy selected by the caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompactionMode {
    /// Generate a model-written summary with the existing summarization pipeline.
    #[default]
    Summarization,
    /// Compact the request context deterministically at its token threshold.
    Cliff,
}

/// Token threshold and number of recent assistant turns to preserve during deterministic compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CliffOptions {
    /// Compaction is eligible when the estimated request size reaches this threshold.
    pub token_budget: u64,
    /// Keep this many recent assistant rounds, with their tool calls and results.
    pub keep_recent_turns: usize,
}

/// Exact invocation data. The original namespace and all argument values are retained.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CliffToolSignature {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub arguments: JsonObject,
}

/// Compacted request messages and the splice boundary that produced them.
#[derive(Clone, Debug, PartialEq)]
pub struct CliffResult {
    /// Replacement request context. Append new turns to this context between cliffs.
    pub context: Context,
    /// Pass this position back on the next call to discard this entire block.
    pub compacted_message_index: usize,
    /// Completed calls selected from the compressed segment, in chronological order.
    pub tool_signatures: Vec<CliffToolSignature>,
}

/// Replace the old portion of a request with deterministic excerpts, without a model call.
///
/// `previous_block` is the position returned by the last Cliff compaction, or `None` for
/// the initial transcript. Use the original context after a `None` result. This occurs
/// below the threshold, when the supplied position is stale, or when compaction cannot
/// reduce the request while preserving the protected messages.
/// A protected prefix or recent round may still exceed the threshold after compaction.
pub fn cliff_compact(
    context: &Context,
    previous_block: Option<usize>,
    options: CliffOptions,
) -> Option<CliffResult> {
    let messages = &context.messages;
    let before = message_tokens(messages);
    if before.saturating_add(fixed_context_tokens(context)) < options.token_budget
        || previous_block.is_some_and(|index| !is_cliff_block(messages.get(index)))
    {
        return None;
    }
    let first_task = messages.iter().enumerate().position(|(index, message)| {
        Some(index) != previous_block && matches!(message, Message::User(_))
    });
    let recent_start = recent_start(messages, options.keep_recent_turns);
    let mut prefix = Vec::new();
    let mut older = Vec::new();
    for (index, message) in messages[..recent_start].iter().enumerate() {
        if Some(index) == previous_block {
            continue;
        }
        if Some(index) == first_task || matches!(message, Message::System(_)) {
            prefix.push(message.clone());
        } else {
            older.push(message);
        }
    }
    if older.is_empty() && previous_block.is_none() {
        return None;
    }

    let (block, tool_signatures) = render_compacted_block(&older);
    let compacted_message_index = prefix.len();
    let latest_usage_timestamp = messages
        .iter()
        .filter_map(|message| match message {
            Message::Assistant(assistant) => Some(assistant.timestamp),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    prefix.push(Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Text(block),
        // Make the rewrite visible to the provider's usage-based cache estimator.
        timestamp: latest_usage_timestamp.saturating_add(1),
    }));
    let first_survivor = prefix.len();
    prefix.extend(
        messages
            .iter()
            .enumerate()
            .skip(recent_start)
            .filter(|(index, _)| Some(*index) != previous_block)
            .map(|(_, message)| message.clone()),
    );
    migrate_reasoning(&older, &mut prefix[first_survivor..]);

    (message_tokens(&prefix) < before).then(|| CliffResult {
        context: Context {
            system_prompt: context.system_prompt.clone(),
            tools: context.tools.clone(),
            messages: prefix,
        },
        compacted_message_index,
        tool_signatures,
    })
}

fn is_cliff_block(message: Option<&Message>) -> bool {
    matches!(message, Some(Message::User(UserMessage { content: UserContent::Text(text), .. }))
        if text.starts_with(CLIFF_HEADER))
}

fn message_tokens(messages: &[Message]) -> u64 {
    // Usage anchors describe a previous request and can become stale after any cliff.
    messages
        .iter()
        .map(estimate_message_tokens)
        .fold(0, u64::saturating_add)
}

fn fixed_context_tokens(context: &Context) -> u64 {
    let system = context
        .system_prompt
        .as_deref()
        .map_or(0, estimate_text_tokens);
    let tools = context
        .tools
        .as_ref()
        .and_then(|tools| serde_json::to_value(tools).ok());
    system.saturating_add(tools.map_or(0, |tools| {
        estimate_text_tokens(&kiana_json::stringify_native(&tools))
    }))
}

fn recent_start(messages: &[Message], turns: usize) -> usize {
    let start = if turns == 0 {
        messages.len()
    } else {
        messages
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, message)| matches!(message, Message::Assistant(_)))
            .nth(turns - 1)
            .map_or(0, |(index, _)| index)
    };
    let paired =
        crate::compaction::ptl::paired_boundaries(messages.len(), messages.iter().enumerate());
    (1..=start)
        .rev()
        .find(|&index| {
            paired[index] && !matches!(messages[index - 1], Message::User(_) | Message::System(_))
        })
        .unwrap_or(0)
}

fn usable_assistant(assistant: &AssistantMessage) -> bool {
    !matches!(
        assistant.stop_reason,
        StopReason::Error | StopReason::Aborted
    )
}

fn tool_resource(call: &ToolCall) -> (Option<&str>, String) {
    const KEYS: &[&str] = &[
        "path",
        "file_path",
        "filePath",
        "notebook_path",
        "target_path",
        "directory",
        "uri",
        "url",
        "resource",
    ];
    let namespace = call.namespace.as_deref();
    for key in KEYS {
        if let Some(resource) = call
            .arguments
            .get(*key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return (
                namespace,
                format!("resource:{}", resource.trim_start_matches("./")),
            );
        }
    }
    let arguments = Value::Object(call.arguments.clone().into_iter().collect());
    let arguments = kiana_json::stringify_canonical_lexical(&arguments);
    (namespace, format!("call:{}:{arguments}", call.name))
}

fn short_output(content: &[UserContentBlock]) -> bool {
    content
        .iter()
        .flat_map(|block| match block {
            UserContentBlock::Text(text) => text.text.chars(),
            UserContentBlock::Image(image) => image.data.chars(),
        })
        .take(MAX_TOOL_OUTPUT_CHARS + 1)
        .count()
        <= MAX_TOOL_OUTPUT_CHARS
}

fn render_compacted_block(older: &[&Message]) -> (String, Vec<CliffToolSignature>) {
    let mut successful_results = HashSet::new();
    let mut resources = HashSet::new();
    let mut signatures = Vec::new();
    let mut records = Vec::new();
    for message in older.iter().rev() {
        match message {
            Message::ToolResult(result) => {
                if !result.is_error {
                    successful_results.insert(result.tool_call_id.as_str());
                }
                if short_output(&result.content) {
                    records.push(json!({"kind": "toolResult", "name": result.tool_name,
                        "id": result.tool_call_id, "content": result.content, "isError": result.is_error}));
                }
            }
            Message::Assistant(assistant) if usable_assistant(assistant) => {
                for content in assistant.content.iter().rev() {
                    match content {
                        AssistantContentBlock::Thinking(thinking)
                            if thinking.redacted != Some(true) && !thinking.thinking.is_empty() =>
                        {
                            let text = thinking
                                .thinking
                                .chars()
                                .take(MAX_THINKING_CHARS)
                                .collect::<String>();
                            records.push(json!({"kind": "thinking", "text": text}));
                        }
                        AssistantContentBlock::ToolCall(call)
                            if successful_results.remove(call.id.as_str())
                                && call.arguments_error.is_none()
                                && resources.insert(tool_resource(call)) =>
                        {
                            let signature = CliffToolSignature {
                                id: call.id.clone(),
                                name: call.name.clone(),
                                namespace: call.namespace.clone(),
                                arguments: call.arguments.clone(),
                            };
                            records.push(json!({"kind": "toolCall", "signature": signature}));
                            signatures.push(signature);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let mut block = CLIFF_HEADER.to_string();
    for record in records.into_iter().rev() {
        block.push_str(&kiana_json::stringify_native(&record));
        block.push('\n');
    }
    signatures.reverse();
    (block, signatures)
}

fn signed_thinking(block: &AssistantContentBlock) -> Option<&ThinkingContent> {
    let AssistantContentBlock::Thinking(thinking) = block else {
        return None;
    };
    thinking
        .thinking_signature
        .as_deref()
        .filter(|signature| !signature.is_empty())
        .map(|_| thinking)
}

fn migrate_reasoning(older: &[&Message], recent: &mut [Message]) {
    let carries_signature = |assistant: &AssistantMessage| {
        assistant
            .content
            .iter()
            .any(|block| signed_thinking(block).is_some())
    };
    let source = older.iter().rev().find_map(|message| match message {
        Message::Assistant(assistant)
            if usable_assistant(assistant) && carries_signature(assistant) =>
        {
            Some(assistant)
        }
        _ => None,
    });
    let destination = recent.iter_mut().find_map(|message| match message {
        Message::Assistant(assistant) if usable_assistant(assistant) => Some(assistant),
        _ => None,
    });
    let (Some(source), Some(destination)) = (source, destination) else {
        return;
    };
    if source.api != destination.api
        || source.provider != destination.provider
        || source.model != destination.model
        || carries_signature(destination)
    {
        return;
    }
    // A signature may authenticate the entire thinking text. Only the excerpt can be truncated.
    destination.content.splice(
        0..0,
        source
            .content
            .iter()
            .filter_map(signed_thinking)
            .cloned()
            .map(AssistantContentBlock::Thinking),
    );
}
