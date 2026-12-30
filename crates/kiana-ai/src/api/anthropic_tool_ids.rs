//! Anthropic tool call ID normalization scoped to assistant turns.

use std::collections::{HashMap, HashSet};

use crate::error::{AiError, AiErrorKind};
use crate::types::{AssistantContentBlock, Message, Model};

pub(super) fn normalize_tool_call_id(id: &str) -> String {
    // TS: `id.replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 64)`。正则按 **UTF-16 code unit**
    // 匹配，因此星平面字符（代理对）会变成两个下划线；`.slice(0, 64)` 同样按 code unit。
    let replaced: Vec<u16> = id
        .encode_utf16()
        .map(|unit| {
            let is_ascii_alphanumeric = u16::from(b'a') <= unit && unit <= u16::from(b'z')
                || u16::from(b'A') <= unit && unit <= u16::from(b'Z')
                || u16::from(b'0') <= unit && unit <= u16::from(b'9');
            if is_ascii_alphanumeric || unit == u16::from(b'_') || unit == u16::from(b'-') {
                unit
            } else {
                u16::from(b'_')
            }
        })
        .take(64)
        .collect();
    String::from_utf16_lossy(&replaced)
}

// Allocate within each assistant turn, reserving already-valid IDs before rewriting others.
pub(super) fn normalize_anthropic_history(
    messages: &mut [Message],
    model: &Model,
) -> Result<(), Box<AiError>> {
    let mut mapping = HashMap::<String, String>::new();
    let mut turn = 0usize;
    for message in messages {
        match message {
            Message::Assistant(assistant) => {
                turn += 1;
                mapping.clear();
                let same_model = crate::cache_engineering::same_reasoning_model(assistant, model);
                let mut used = HashSet::new();
                let mut originals = HashSet::new();
                for block in &assistant.content {
                    if let AssistantContentBlock::ToolCall(call) = block {
                        if !originals.insert(call.id.clone()) {
                            return Err(Box::new(AiError::new(
                                AiErrorKind::Request,
                                format!(
                                    "Ambiguous tool call IDs in assistant turn {turn}: duplicate source ID {:?}",
                                    call.id
                                ),
                            )));
                        }
                        if same_model
                            || (!call.id.is_empty() && normalize_tool_call_id(&call.id) == call.id)
                        {
                            used.insert(call.id.clone());
                        }
                    }
                }
                for block in &mut assistant.content {
                    if let AssistantContentBlock::ToolCall(call) = block {
                        let original = call.id.clone();
                        if !same_model
                            && (original.is_empty()
                                || normalize_tool_call_id(&original) != original)
                        {
                            let base = normalize_tool_call_id(&original);
                            let mut candidate = if base.is_empty() {
                                "tool".to_string()
                            } else {
                                base.clone()
                            };
                            let mut suffix = 1usize;
                            while used.contains(&candidate) {
                                let tail = format!("_{suffix}");
                                let prefix_len = base.len().min(64 - tail.len());
                                candidate = format!("{}{tail}", &base[..prefix_len]);
                                suffix += 1;
                            }
                            used.insert(candidate.clone());
                            call.id = candidate;
                        }
                        mapping.insert(original, call.id.clone());
                    }
                }
            }
            Message::ToolResult(result) => {
                if let Some(id) = mapping.get(&result.tool_call_id) {
                    result.tool_call_id = id.clone();
                }
            }
            Message::User(_) => mapping.clear(),
            Message::System(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::normalize_tool_call_id;

    #[test]
    fn tool_call_ids_normalize_like_the_ts_regex() {
        assert_eq!(normalize_tool_call_id("a.b/c"), "a_b_c");
        assert_eq!(normalize_tool_call_id(&"x".repeat(80)), "x".repeat(64));
    }
}
