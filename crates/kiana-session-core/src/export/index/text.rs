//! Readable text exports with the full session payload for lossless recovery.

use kiana_ai::types::JsonValue;

use super::SessionData;
use super::payload::session_data_json_string;

pub(super) fn generate_text(data: &SessionData, markdown: bool) -> String {
    let mut output = String::new();
    push_heading(&mut output, 1, "Kiana session", markdown);
    if let Some(prompt) = &data.system_prompt {
        push_heading(&mut output, 2, "System prompt", markdown);
        push_block(&mut output, prompt, "text", markdown);
    }
    for entry in &data.entries {
        let Some(message) = entry.get("message") else {
            continue;
        };
        let label = match message.get("role").and_then(JsonValue::as_str) {
            Some("user") => "User",
            Some("assistant") => "Assistant",
            Some("system") => "System",
            Some("toolResult") => "Tool result",
            _ => "Message",
        };
        let Some(content) = message.get("content") else {
            continue;
        };
        push_heading(&mut output, 2, label, markdown);
        if let Some(text) = content.as_str() {
            push_block(&mut output, text, "text", markdown);
        } else if let Some(blocks) = content.as_array() {
            for block in blocks {
                let text = match block.get("type").and_then(JsonValue::as_str) {
                    Some("text") => block.get("text"),
                    Some("thinking") => block.get("thinking"),
                    _ => None,
                };
                if let Some(text) = text.and_then(JsonValue::as_str) {
                    push_block(&mut output, text, "text", markdown);
                }
            }
        }
    }
    push_heading(&mut output, 2, "Session data", markdown);
    push_block(
        &mut output,
        &session_data_json_string(data, false),
        "json",
        markdown,
    );
    output
}

fn push_heading(output: &mut String, level: usize, title: &str, markdown: bool) {
    if markdown {
        output.push_str(&"#".repeat(level));
        output.push(' ');
    }
    output.push_str(title);
    output.push_str("\n\n");
}

fn push_block(output: &mut String, text: &str, language: &str, markdown: bool) {
    if markdown {
        // A fence longer than every backtick run keeps even literal Markdown or HTML intact.
        let longest_run = text
            .split(|character| character != '`')
            .map(str::len)
            .max()
            .unwrap_or_default();
        let fence = "`".repeat(3.max(longest_run + 1));
        output.push_str(&fence);
        output.push_str(language);
        output.push('\n');
        output.push_str(text);
        output.push('\n');
        output.push_str(&fence);
    } else {
        output.push_str(text);
    }
    output.push_str("\n\n");
}
