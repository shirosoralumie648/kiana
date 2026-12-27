//! Bounded transcript evidence for compaction. Binary payloads stay in the transcript.

use std::collections::HashSet;

use crate::messages::convert_to_llm;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{AssistantContentBlock, JsonValue, Message, UserContent, UserContentBlock};

use crate::compaction::pruning::tool_result_text;

const HANDLE_SCHEMES: &[&str] = &["artifact", "image", "audio", "file", "attachment", "media"];

pub(crate) fn message_anchor(index: usize, timestamp: i64) -> String {
    format!("msg:{timestamp}/{}", index + 1)
}

pub(super) fn handles(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\''
                    | '`'
                    | '<'
                    | '>'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | ','
                    | '，'
                    | '。'
                    | '、'
                    | '「'
                    | '」'
                    | '“'
                    | '”'
            )
    })
    .filter_map(|token| {
        let (start, _) = token.split_once("://")?;
        let scheme = start
            .rsplit_once(|ch: char| !ch.is_ascii_alphabetic())
            .map_or(start, |(_, scheme)| scheme);
        if !HANDLE_SCHEMES.contains(&scheme) {
            return None;
        }
        let handle = token[start.len() - scheme.len()..].trim_end_matches(['.', ';', '；', '!']);
        (handle.len() > scheme.len() + 3 && seen.insert(handle)).then(|| handle.to_owned())
    })
    .collect()
}

pub(crate) fn media_handles(message: &AgentMessage, index: usize) -> Vec<String> {
    let mut references = Vec::new();
    match message {
        AgentMessage::Standard(Message::User(user)) => {
            references.extend(user_handles(&user.content, index, user.timestamp));
        }
        AgentMessage::Standard(Message::ToolResult(result)) => {
            references.extend(block_handles(&result.content, index, result.timestamp));
            if let Some(details) = &result.details {
                extend_json_handles(&mut references, std::iter::once(details));
            }
        }
        AgentMessage::Standard(Message::Assistant(assistant)) => {
            for block in &assistant.content {
                match block {
                    AssistantContentBlock::Text(text) => references.extend(handles(&text.text)),
                    AssistantContentBlock::ToolCall(call) => {
                        extend_json_handles(&mut references, call.arguments.values());
                    }
                    AssistantContentBlock::Thinking(_) => {}
                    AssistantContentBlock::Citation(citation) => {
                        references.extend(handles(&citation.url));
                    }
                    AssistantContentBlock::ServerToolUse(call) => {
                        extend_json_handles(&mut references, call.input.values());
                    }
                    AssistantContentBlock::WebSearchToolResult(result) => {
                        extend_json_handles(&mut references, std::iter::once(&result.content));
                    }
                    AssistantContentBlock::WebSearchCall(call) => {
                        if let Some(action) = &call.action {
                            extend_json_handles(&mut references, std::iter::once(action));
                        }
                    }
                }
            }
        }
        AgentMessage::Custom(_) => {
            for converted in convert_to_llm(std::slice::from_ref(message)) {
                if let Message::User(user) = converted {
                    references.extend(user_handles(&user.content, index, user.timestamp));
                }
            }
        }
        AgentMessage::Standard(Message::System(_)) => {}
    }
    references
}

fn user_handles(content: &UserContent, index: usize, timestamp: i64) -> Vec<String> {
    match content {
        UserContent::Text(text) => handles(text),
        UserContent::Blocks(blocks) => block_handles(blocks, index, timestamp),
    }
}

fn extend_json_handles<'a>(
    references: &mut Vec<String>,
    values: impl IntoIterator<Item = &'a JsonValue>,
) {
    let mut pending: Vec<_> = values.into_iter().collect();
    while let Some(value) = pending.pop() {
        match value {
            JsonValue::String(text) => references.extend(handles(text)),
            JsonValue::Array(items) => pending.extend(items.iter().rev()),
            JsonValue::Object(fields) => pending.extend(fields.values().rev()),
            _ => {}
        }
    }
}

fn block_handles(blocks: &[UserContentBlock], index: usize, timestamp: i64) -> Vec<String> {
    let mut references = Vec::new();
    for (block_index, block) in blocks.iter().enumerate() {
        match block {
            UserContentBlock::Text(text) => references.extend(handles(&text.text)),
            UserContentBlock::Image(image) => references.push(format!(
                "{}/image:{} ({})",
                message_anchor(index, timestamp),
                block_index + 1,
                image.mime_type,
            )),
        }
    }
    references
}

/// Preserve the start and outcome of a large result, even when its raw body is discarded.
pub(crate) fn bulky_tool_digest(message: &AgentMessage, chinese: bool) -> Option<String> {
    let AgentMessage::Standard(Message::ToolResult(result)) = message else {
        return None;
    };
    let text = tool_result_text(result);
    let size = text.chars().count();
    if size <= 600 {
        return None;
    }
    let start: String = text.trim_start().chars().take(170).collect();
    let tail_offset = text
        .trim_end()
        .char_indices()
        .rev()
        .nth(119)
        .map_or(0, |(index, _)| index);
    let tail = text.trim_end()[tail_offset..].replace(['\r', '\n'], " ");
    let start = start.replace(['\r', '\n'], " ");
    let name = &result.tool_name;
    Some(match (chinese, result.is_error) {
        (true, true) => format!("{name} 输出失败（{size} 字符）：{start} … {tail}"),
        (true, false) => format!("{name} 输出（{size} 字符）：{start} … {tail}"),
        (false, true) => format!("{name} failed ({size} output chars): {start} … {tail}"),
        (false, false) => format!("{name} returned {size} output chars: {start} … {tail}"),
    })
}
