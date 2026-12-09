//! Limits for model-visible MCP output and the structured result delivered to scripts.

use kiana_ai::types::UserContentBlock;
use kiana_mcp::CallToolResult;
use serde_json::Value;

use super::{McpOutputSaver, default_output_saver, text_block, text_of};
use crate::builtins::mcp::metadata::{is_invisible, sanitize_mcp_json};

/// UTF-8 byte cap for the combined text blocks before the truncation notice is added.
pub const MCP_OUTPUT_MAX_BYTES: usize = 20 * 1024;
const MAX_OUTPUT_IMAGES: usize = 4;
const MAX_OUTPUT_IMAGE_BYTES: usize = 1024 * 1024;

#[derive(Default)]
struct ImageBudget {
    count: usize,
    bytes: usize,
}

impl ImageBudget {
    fn include(&mut self, bytes: usize) -> bool {
        let total = self.bytes.saturating_add(bytes);
        if self.count == MAX_OUTPUT_IMAGES || total > MAX_OUTPUT_IMAGE_BYTES {
            return false;
        }
        self.count += 1;
        self.bytes = total;
        true
    }
}

fn image_notice(omitted: usize) -> String {
    format!("[MCP image output truncated: {omitted} image block(s) omitted]")
}

fn limit_images(content: &mut Vec<UserContentBlock>) -> usize {
    let mut budget = ImageBudget::default();
    let mut omitted = 0;
    content.retain_mut(|block| match block {
        UserContentBlock::Text(block) => {
            block.text.retain(|character| !is_invisible(character));
            true
        }
        UserContentBlock::Image(block) => {
            let include = budget.include(block.data.len().saturating_add(block.mime_type.len()));
            if include {
                block.mime_type.retain(|character| !is_invisible(character));
            } else {
                omitted += 1;
            }
            include
        }
    });
    omitted
}

/// Apply Unicode cleanup and per-result budgets. Images keep their order, and excess
/// blocks are omitted with one notice. Long text retains its beginning and end
/// and, when saving succeeds, links to the full sanitized text.
pub async fn limit_mcp_content(
    mut content: Vec<UserContentBlock>,
    save_output: Option<McpOutputSaver>,
) -> (Vec<UserContentBlock>, Option<String>) {
    let omitted = limit_images(&mut content);
    let combined = text_of(&content);
    let truncation = kiana_tools::truncate::truncate_middle(&combined, MCP_OUTPUT_MAX_BYTES);
    let mut full_output_path = None;
    if truncation.truncated {
        let saver = save_output.unwrap_or_else(default_output_saver);
        let where_ = match saver(combined.into_bytes(), ".txt".to_string()).await {
            Ok(path) => {
                let note = format!("[Full output: {path} (read it with offset/limit)]");
                full_output_path = Some(path);
                note
            }
            Err(error) => format!("[Could not save the full output: {error}]"),
        };
        let tokens = truncation.total_bytes.div_ceil(4);
        let total_lines = truncation.total_lines;
        let text = format!(
            "Warning: truncated output (original token count: {tokens})\nTotal output lines: {total_lines}\n\n{}\n\n{where_}",
            truncation.content
        );
        content.retain(|block| matches!(block, UserContentBlock::Image(_)));
        content.insert(0, text_block(text));
    }
    if omitted > 0 {
        content.push(text_block(image_notice(omitted)));
    }
    (content, full_output_path)
}

fn image_bytes(block: &Value) -> Option<usize> {
    let (data, mime_type) = match block.get("type").and_then(Value::as_str)? {
        "image" => (block.get("data"), block.get("mimeType")),
        "resource" => {
            let resource = block.get("resource")?;
            let mime_type = resource.get("mimeType")?;
            if !mime_type.as_str()?.starts_with("image/") {
                return None;
            }
            (resource.get("blob"), Some(mime_type))
        }
        _ => return None,
    };
    let bytes = |value: Option<&Value>| match value {
        // A lenient protocol decoder can preserve malformed image data. Measure its
        // serialized size before deciding whether to let it reach a script.
        Some(Value::String(text)) => text.len(),
        Some(value) => kiana_json::stringify(value).len(),
        None => 0,
    };
    Some(bytes(data).saturating_add(bytes(mime_type)))
}

pub(super) fn script_result(result: &CallToolResult) -> Value {
    let mut value = serde_json::to_value(result).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.shift_remove("_meta");
        if let Some(Value::Array(content)) = map.get_mut("content") {
            let mut budget = ImageBudget::default();
            let previous = content.len();
            content.retain(|block| image_bytes(block).is_none_or(|bytes| budget.include(bytes)));
            let omitted = previous - content.len();
            if omitted > 0 {
                content.push(serde_json::json!({ "type": "text", "text": image_notice(omitted) }));
            }
        }
    }
    sanitize_mcp_json(&mut value);
    kiana_json::js_object::sort_js_keys(&value)
}
