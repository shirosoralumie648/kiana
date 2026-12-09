//! Text handling for untrusted MCP metadata and results.

use std::borrow::Cow;

use kiana_mcp::{Prompt, Tool};
use serde_json::{Map, Value};

pub(crate) const MAX_MCP_METADATA_CHARS: usize = 2_048;
pub(crate) const METADATA_TRUNCATED: &str = "… [truncated]";

pub(crate) fn is_invisible(character: char) -> bool {
    matches!(
        character,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

pub(crate) fn sanitize_mcp_text(text: &str) -> Cow<'_, str> {
    if text.contains(is_invisible) {
        Cow::Owned(
            text.chars()
                .filter(|character| !is_invisible(*character))
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    }
}

pub(crate) fn limit_mcp_metadata(text: &str) -> String {
    let mut visible = text.chars().filter(|character| !is_invisible(*character));
    let mut limited: String = visible.by_ref().take(MAX_MCP_METADATA_CHARS).collect();
    if visible.next().is_some() {
        limited.push_str(METADATA_TRUNCATED);
    }
    limited
}

pub(super) fn sanitize_instructions(text: String) -> String {
    limit_mcp_metadata(kiana_json::js_trim(&sanitize_mcp_text(&text)))
}

pub(super) fn sanitize_mcp_json(value: &mut Value) {
    match value {
        Value::String(text) => text.retain(|character| !is_invisible(character)),
        Value::Array(items) => items.iter_mut().for_each(sanitize_mcp_json),
        Value::Object(entries) => entries.values_mut().for_each(sanitize_mcp_json),
        _ => {}
    }
}

fn bound_optional_text(text: &mut Option<String>) {
    if let Some(text) = text {
        *text = limit_mcp_metadata(text);
    }
}

pub(super) fn sanitize_tools(mut tools: Vec<Tool>) -> Vec<Tool> {
    for tool in &mut tools {
        bound_optional_text(&mut tool.title);
        bound_optional_text(&mut tool.description);
        if let Some(annotations) = &mut tool.annotations {
            bound_optional_text(&mut annotations.title);
        }
        sanitize_schema(&mut tool.input_schema);
        if let Some(output) = &mut tool.output_schema {
            sanitize_schema(output);
        } else if let Some(output) = tool.extra.get_mut("outputSchema") {
            sanitize_schema_value(output);
        }
    }
    tools
}

fn sanitize_schema_value(value: &mut Value) {
    match value {
        Value::Object(schema) => sanitize_schema(schema),
        Value::Array(items) => items.iter_mut().for_each(sanitize_schema_value),
        _ => {}
    }
}

// JSON Schema annotations are display text. Property names and assertions still
// describe the exact values accepted by the server.
fn sanitize_schema(schema: &mut Map<String, Value>) {
    for (key, value) in schema {
        match (key.as_str(), value) {
            ("title" | "description" | "$comment", Value::String(text)) => {
                *text = limit_mcp_metadata(text);
            }
            (
                "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas",
                Value::Object(children),
            ) => {
                children.values_mut().for_each(sanitize_schema_value);
            }
            (
                "allOf"
                | "anyOf"
                | "oneOf"
                | "not"
                | "if"
                | "then"
                | "else"
                | "items"
                | "prefixItems"
                | "contains"
                | "additionalItems"
                | "additionalProperties"
                | "unevaluatedItems"
                | "unevaluatedProperties"
                | "propertyNames",
                value,
            ) => {
                sanitize_schema_value(value);
            }
            _ => {}
        }
    }
}

pub(super) fn sanitize_prompts(mut prompts: Vec<Prompt>) -> Vec<Prompt> {
    for prompt in &mut prompts {
        bound_optional_text(&mut prompt.title);
        bound_optional_text(&mut prompt.description);
        for argument in prompt.arguments.iter_mut().flatten() {
            bound_optional_text(&mut argument.description);
        }
    }
    prompts
}
