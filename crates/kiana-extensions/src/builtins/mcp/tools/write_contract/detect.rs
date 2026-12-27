//! 冲突识别：结构化字段、错误码、状态码与错误消息。

use kiana_mcp::protocol_types::{CallToolResult, ContentBlock};
use serde_json::{Map, Value};

use super::contract::ConflictRule;
use super::receipts::{lookup_map_path, truncate_chars};

const MAX_ORIGINAL_ERROR_CHARS: usize = 2_000;

fn result_objects(result: &CallToolResult) -> Vec<&Map<String, Value>> {
    let mut objects = Vec::new();
    if let Some(map) = result
        .structured_content
        .as_ref()
        .and_then(Value::as_object)
    {
        objects.push(map);
    }
    if let Some(meta) = &result.meta {
        objects.push(meta);
    }
    objects.push(&result.extra);
    objects
}

fn result_is_error(result: &CallToolResult) -> bool {
    result.is_error == Some(true) || kiana_json::js_string::is_truthy(result.extra.get("isError"))
}

const ERROR_CODE_KEYS: &[&str] = &["errorCode", "error_code", "code", "error", "reason"];
const STATUS_KEYS: &[&str] = &[
    "status",
    "statusCode",
    "status_code",
    "httpStatus",
    "http_status",
    "code",
];

fn key_is_error_code(key: &str) -> bool {
    ERROR_CODE_KEYS
        .iter()
        .any(|candidate| key.eq_ignore_ascii_case(candidate))
}

fn key_is_status(key: &str) -> bool {
    STATUS_KEYS
        .iter()
        .any(|candidate| key.eq_ignore_ascii_case(candidate))
}

fn field_matches_code(value: &Value, expected: &str) -> bool {
    match value {
        Value::String(text) => text.trim().eq_ignore_ascii_case(expected),
        Value::Number(number) => number.to_string() == expected,
        Value::Object(map) => ["code", "errorCode", "error_code", "type"]
            .iter()
            .filter_map(|key| map.get(*key))
            .any(|inner| field_matches_code(inner, expected)),
        _ => false,
    }
}

fn field_matches_status(value: &Value, expected: u16) -> bool {
    match value {
        Value::Number(number) => number.as_u64() == Some(u64::from(expected)),
        Value::String(text) => text.trim() == expected.to_string(),
        Value::Object(map) => ["status", "statusCode", "code"]
            .iter()
            .filter_map(|key| map.get(*key))
            .any(|inner| field_matches_status(inner, expected)),
        _ => false,
    }
}

fn message_haystack(result: &CallToolResult) -> String {
    let mut parts = Vec::new();
    for block in &result.content {
        if let ContentBlock::Text(text) = block {
            parts.push(text.text.clone());
        }
    }
    if let Some(structured) = &result.structured_content {
        parts.push(kiana_json::stringify(structured));
    }
    if let Some(meta) = &result.meta {
        parts.push(kiana_json::stringify(&Value::Object(meta.clone())));
    }
    if !result.extra.is_empty() {
        parts.push(kiana_json::stringify(&Value::Object(result.extra.clone())));
    }
    parts.join("\n").to_lowercase()
}

pub(super) fn detect_conflict(rule: &ConflictRule, result: &CallToolResult) -> Option<String> {
    let objects = result_objects(result);
    for field in &rule.structured_fields {
        if objects.iter().any(|map| {
            lookup_map_path(map, field)
                .is_some_and(|value| kiana_json::js_string::is_truthy(Some(value)))
        }) {
            return Some(format!("structuredField:{field}"));
        }
    }
    for code in &rule.error_codes {
        if objects.iter().any(|map| {
            map.iter()
                .any(|(key, value)| key_is_error_code(key) && field_matches_code(value, code))
        }) {
            return Some(format!("errorCode:{code}"));
        }
    }
    for status in &rule.status_codes {
        if objects.iter().any(|map| {
            map.iter()
                .any(|(key, value)| key_is_status(key) && field_matches_status(value, *status))
        }) {
            return Some(format!("statusCode:{status}"));
        }
    }
    if result_is_error(result) && !rule.message_contains.is_empty() {
        let haystack = message_haystack(result);
        for needle in &rule.message_contains {
            if haystack.contains(&needle.to_lowercase()) {
                return Some(format!("messageContains:{needle}"));
            }
        }
    }
    None
}

pub(super) fn original_error_text(result: &CallToolResult) -> String {
    let mut parts = Vec::new();
    for block in &result.content {
        if let ContentBlock::Text(text) = block
            && !text.text.trim().is_empty()
        {
            parts.push(text.text.trim().to_owned());
        }
    }
    if parts.is_empty()
        && let Some(value) = &result.structured_content
    {
        parts.push(kiana_json::stringify(value));
    }
    let joined = parts.join("\n");
    let redacted = kiana_core::artifact_store::redact_secrets(&joined).0;
    truncate_chars(&redacted, MAX_ORIGINAL_ERROR_CHARS)
}
