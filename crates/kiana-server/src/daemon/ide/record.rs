//! 只读的会话执行记录（#242）。
//!
//! `GET /api/v1/spaces/:id/record?session_id=<id>[&step=<entry_id>][&max_bytes=<n>]`
//!
//! 读取该 Space 的会话 JSONL 文件，把每条记录投影为
//! `{entry_id, timestamp_ms, kind, payload}`；带 `step` 时返回该条目 toolResult 内容的全文。

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use hyper::{Response, StatusCode};
use kiana_session::approval_broker::{parse_decision, parse_request};
use kiana_session_core::session_manager::{SessionEntry, SessionManager, assert_valid_session_id};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::daemon::{ServerBody, json_response, query_param};

use super::{Ide, IdeError, Space};

const DEFAULT_MAX_BYTES: usize = 32 * 1024;
const MAX_STEP_BYTES: usize = 8 * 1024 * 1024;
const BACKGROUND_TASK_CUSTOM_TYPE: &str = "kiana.background-task";

/// 路由 `GET /api/v1/spaces/:id/record`。
pub(in crate::daemon) async fn route(
    ide: &Arc<Ide>,
    space_id: &str,
    agent_dir: &Path,
    query: Option<&str>,
    cancel: &CancellationToken,
) -> Response<ServerBody> {
    let ide = Arc::clone(ide);
    let space_id = space_id.to_owned();
    let agent_dir = agent_dir.to_owned();
    let query = query.map(str::to_owned);
    let cancel = cancel.clone();
    let result = tokio::task::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err(IdeError::invalid("Request cancelled"));
        }
        respond(&ide, &space_id, &agent_dir, query.as_deref())
    })
    .await;
    match result {
        Ok(Ok(value)) => json_response(&value),
        Ok(Err(error)) => error.into_response(),
        Err(_) => IdeError::internal().into_response(),
    }
}

fn respond(
    ide: &Ide,
    space_id: &str,
    agent_dir: &Path,
    query: Option<&str>,
) -> Result<Value, IdeError> {
    let space = trusted_space(ide, space_id)?;
    let session_id = query_param(query, "session_id")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| IdeError::invalid("session_id is required"))?;
    if session_id.contains("..") || assert_valid_session_id(&session_id).is_err() {
        return Err(IdeError::invalid("Invalid session_id"));
    }
    let cwd = space.root.to_string_lossy().into_owned();
    let home_root = kiana_session::workspace_home::root(agent_dir, None);
    let home_dir = kiana_session::workspace_home::directory(&home_root, &space.root)
        .map_err(|_| IdeError::internal())?
        .to_string_lossy()
        .into_owned();
    let path = SessionManager::find_by_id(&cwd, &session_id, Some(&home_dir))
        .map_err(|_| IdeError::internal())?
        .ok_or_else(|| IdeError::not_found("Session record not found"))?;
    let bytes = std::fs::read(&path).map_err(|_| IdeError::internal())?;
    let parsed = parse_lines(&String::from_utf8_lossy(&bytes));
    if let Some(entry_id) = query_param(query, "step").filter(|value| !value.is_empty()) {
        return step_response(&session_id, &entry_id, &parsed.entries);
    }
    let max_bytes = max_bytes_param(query)?;
    let entries: Vec<Value> = parsed
        .entries
        .iter()
        .map(|entry| record_entry(entry, max_bytes))
        .collect();
    Ok(json!({
        "session_id": session_id,
        "generated_at_ms": now_ms(),
        "step_count": entries.len(),
        "skipped_lines": parsed.skipped,
        "entries": entries,
    }))
}

fn trusted_space(ide: &Ide, space_id: &str) -> Result<Arc<Space>, IdeError> {
    let space = ide.space(space_id)?;
    if !space.trusted() {
        return Err(IdeError::new(
            StatusCode::FORBIDDEN,
            "E_WORKSPACE_UNTRUSTED",
            "Execution records require a trusted Space",
        ));
    }
    Ok(space)
}

struct ParsedLines {
    entries: Vec<Value>,
    skipped: usize,
}

fn parse_lines(text: &str) -> ParsedLines {
    let mut entries = Vec::new();
    let mut skipped = 0usize;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match kiana_json::js_parse::parse(line) {
            Ok(Value::Object(object)) => {
                if object.get("type").and_then(Value::as_str) == Some("session") {
                    continue;
                }
                entries.push(Value::Object(object));
            }
            _ => skipped += 1,
        }
    }
    ParsedLines { entries, skipped }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn max_bytes_param(query: Option<&str>) -> Result<usize, IdeError> {
    let Some(raw) = query_param(query, "max_bytes").filter(|value| !value.is_empty()) else {
        return Ok(DEFAULT_MAX_BYTES);
    };
    let value = raw
        .parse::<usize>()
        .map_err(|_| IdeError::invalid("max_bytes must be a number"))?;
    Ok(value.min(MAX_STEP_BYTES))
}

fn timestamp_ms(value: &Value) -> i64 {
    value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(kiana_ai::model_catalog::js_date_parse)
        .map(|millis| millis as i64)
        .unwrap_or(0)
}

fn record_entry(value: &Value, max_bytes: usize) -> Value {
    let (kind, payload) = entry_kind_payload(value, max_bytes);
    json!({
        "entry_id": value.get("id").and_then(Value::as_str).unwrap_or_default(),
        "timestamp_ms": timestamp_ms(value),
        "kind": kind,
        "payload": payload,
    })
}

fn entry_kind_payload(value: &Value, max_bytes: usize) -> (&'static str, Value) {
    match value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "message" => ("message", message_payload(value, max_bytes)),
        "custom" => custom_payload(value),
        "custom_message" => custom_message_payload(value),
        "compaction" => ("compaction", json!({ "data": value })),
        "model_change" => ("model_change", json!({ "data": value })),
        "usage" => ("usage", json!({ "data": value })),
        _ => ("other", json!({ "data": value })),
    }
}

fn message_payload(value: &Value, max_bytes: usize) -> Value {
    let message = value.get("message").cloned().unwrap_or(Value::Null);
    let role = message
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if role != "toolResult" {
        return json!({ "role": role, "message": without_thinking(message) });
    }
    let content = message.get("content").cloned().unwrap_or(Value::Null);
    let text = content_text(&content);
    let total_bytes = text.len();
    let total_lines = line_count(&text);
    let truncated = total_bytes > max_bytes;
    let message = if truncated {
        truncate_message_content(message, max_bytes)
    } else {
        message
    };
    json!({
        "role": role,
        "message": message,
        "content_total_bytes": total_bytes,
        "content_total_lines": total_lines,
        "content_truncated": truncated,
    })
}

fn without_thinking(mut message: Value) -> Value {
    if let Some(object) = message.as_object_mut() {
        object.remove("reasoning");
        object.remove("thinking");
    }
    if let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut) {
        blocks.retain(|block| {
            !matches!(
                block.get("type").and_then(Value::as_str),
                Some("thinking" | "reasoning")
            )
        });
    }
    message
}

fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn line_count(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.lines().count()
    }
}

fn truncate_text(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn truncate_message_content(mut message: Value, max_bytes: usize) -> Value {
    let Some(content) = message.get("content").cloned() else {
        return message;
    };
    match content {
        Value::String(text) => {
            message["content"] = Value::String(truncate_text(&text, max_bytes).to_owned());
        }
        Value::Array(blocks) => {
            let mut remaining = max_bytes;
            let mut kept = Vec::new();
            for mut block in blocks {
                let Some(text) = block.get("text").and_then(Value::as_str) else {
                    kept.push(block);
                    continue;
                };
                if remaining == 0 {
                    continue;
                }
                let piece = truncate_text(text, remaining).to_owned();
                remaining -= piece.len();
                block["text"] = Value::String(piece);
                kept.push(block);
            }
            message["content"] = Value::Array(kept);
        }
        _ => {}
    }
    message
}

fn custom_payload(value: &Value) -> (&'static str, Value) {
    let custom_type = value
        .get("customType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match custom_type {
        "kiana.approval.request" => match parse_approval_request(value) {
            Some(record) => ("approval_request", record),
            None => ("other", other_payload(value, custom_type)),
        },
        "kiana.approval.decision" => match parse_approval_decision(value) {
            Some(record) => ("approval_decision", record),
            None => ("other", other_payload(value, custom_type)),
        },
        "kiana.approval.execution" => ("approval_execution", approval_execution_payload(value)),
        _ => ("other", other_payload(value, custom_type)),
    }
}

fn parse_approval_request(value: &Value) -> Option<Value> {
    let entry: SessionEntry = serde_json::from_value(value.clone()).ok()?;
    let record = parse_request(&entry)?;
    serde_json::to_value(record).ok()
}

fn parse_approval_decision(value: &Value) -> Option<Value> {
    let entry: SessionEntry = serde_json::from_value(value.clone()).ok()?;
    let record = parse_decision(&entry)?;
    serde_json::to_value(record).ok()
}

fn approval_execution_payload(value: &Value) -> Value {
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    let approval_id = data
        .get("approvalId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let phase = data
        .get("phase")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let at_ms = data.get("atMs").cloned().unwrap_or(Value::Null);
    let payload_data = data.get("data").cloned().unwrap_or(Value::Null);
    json!({
        "approval_id": approval_id,
        "phase": phase,
        "at_ms": at_ms,
        "data": payload_data,
    })
}

fn custom_message_payload(value: &Value) -> (&'static str, Value) {
    let custom_type = value
        .get("customType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if custom_type == BACKGROUND_TASK_CUSTOM_TYPE {
        return (
            "background_task",
            json!({
                "custom_type": custom_type,
                "content": value.get("content").cloned().unwrap_or(Value::Null),
                "details": value.get("details").cloned().unwrap_or(Value::Null),
            }),
        );
    }
    ("other", other_payload(value, custom_type))
}

fn other_payload(value: &Value, custom_type: &str) -> Value {
    if custom_type.is_empty() {
        json!({ "data": value })
    } else {
        json!({ "custom_type": custom_type, "data": value })
    }
}

fn step_response(session_id: &str, entry_id: &str, entries: &[Value]) -> Result<Value, IdeError> {
    let entry = entries
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(entry_id))
        .ok_or_else(|| IdeError::not_found("Session record step not found"))?;
    let content = entry
        .get("message")
        .and_then(|message| message.get("content"))
        .cloned()
        .unwrap_or(Value::Null);
    let text = if content.is_null() {
        kiana_json::js_object::stringify(entry)
    } else {
        content_text(&content)
    };
    let total_bytes = text.len();
    let total_lines = line_count(&text);
    let truncated = total_bytes > MAX_STEP_BYTES;
    let content = if truncated {
        truncate_text(&text, MAX_STEP_BYTES).to_owned()
    } else {
        text
    };
    Ok(json!({
        "session_id": session_id,
        "entry_id": entry_id,
        "content": content,
        "content_total_bytes": total_bytes,
        "content_total_lines": total_lines,
        "content_truncated": truncated,
    }))
}

#[cfg(test)]
#[path = "record/tests.rs"]
mod tests;
