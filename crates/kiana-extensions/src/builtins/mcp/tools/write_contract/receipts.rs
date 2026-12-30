//! 读取回执、指标与结果字段/头提取。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_mcp::protocol_types::{CallToolResult, ContentBlock};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::contract::{WriteContract, WriteMode};

/// 读取回执。只保存在当前会话内存中，不落盘。
#[derive(Debug, Clone)]
pub(super) struct ReadReceipt {
    pub(super) server: String,
    pub(super) object_id: Value,
    pub(super) object_key: String,
    pub(super) revision: Value,
    pub(super) read_at_ms: u64,
    pub(super) tool_call_id: String,
    pub(super) args_sha256: String,
    pub(super) output_sha256: String,
    pub(super) snapshot: Value,
    pub(super) mode: WriteMode,
    pub(super) stale: bool,
    pub(super) stale_reason: Option<String>,
}

impl ReadReceipt {
    pub(super) fn to_json(&self) -> Value {
        json!({
            "server": self.server.as_str(),
            "objectId": &self.object_id,
            "objectKey": self.object_key.as_str(),
            "revision": &self.revision,
            "readAtMs": self.read_at_ms,
            "readAt": format_time(self.read_at_ms),
            "toolCallId": self.tool_call_id.as_str(),
            "argsSha256": self.args_sha256.as_str(),
            "outputSha256": self.output_sha256.as_str(),
            "mode": self.mode,
            "stale": self.stale,
            "staleReason": self.stale_reason.as_deref(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ReceiptKey {
    pub(super) session: String,
    pub(super) server: String,
    pub(super) object: String,
}

/// 写合同相关指标。只随工具结果 `details.writeGuard.metrics` 输出，不上传。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::builtins::mcp) struct WriteMetrics {
    pub(super) conflict_blocks: u64,
    pub(super) conflict_refresh_failures: u64,
    pub(super) refused_missing_receipt: u64,
    pub(super) refused_stale_receipt: u64,
    pub(super) refused_invalid_arguments: u64,
    pub(super) normal_write_blocks: u64,
    pub(super) refresh_reads: u64,
    pub(super) refresh_latency_ms_total: u64,
    pub(super) writes_dispatched: u64,
    pub(super) writes_applied: u64,
    pub(super) writes_by_object: BTreeMap<String, u64>,
    pub(super) writes_applied_by_object: BTreeMap<String, u64>,
}

#[derive(Debug, Default)]
struct ReceiptState {
    receipts: HashMap<ReceiptKey, ReadReceipt>,
    metrics: WriteMetrics,
}

/// 会话内读取回执与指标存储。克隆共享同一份状态。
#[derive(Debug, Clone, Default)]
pub(in crate::builtins::mcp) struct WriteReceipts {
    state: Arc<Mutex<ReceiptState>>,
}

impl WriteReceipts {
    fn lock(&self) -> std::sync::MutexGuard<'_, ReceiptState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(in crate::builtins::mcp) fn clear(&self) {
        let mut state = self.lock();
        state.receipts.clear();
        state.metrics = WriteMetrics::default();
    }

    pub(in crate::builtins::mcp) fn metrics(&self) -> WriteMetrics {
        self.lock().metrics.clone()
    }

    pub(super) fn lookup(&self, key: &ReceiptKey) -> Option<ReadReceipt> {
        self.lock().receipts.get(key).cloned()
    }

    pub(super) fn record(&self, key: ReceiptKey, receipt: ReadReceipt) {
        self.lock().receipts.insert(key, receipt);
    }

    pub(super) fn mark_stale(&self, key: &ReceiptKey, reason: &str) {
        if let Some(receipt) = self.lock().receipts.get_mut(key) {
            receipt.stale = true;
            receipt.stale_reason = Some(reason.to_owned());
        }
    }

    pub(super) fn bump(&self, update: impl FnOnce(&mut WriteMetrics)) {
        update(&mut self.lock().metrics);
    }

    #[cfg(test)]
    pub(super) fn receipt_for(
        &self,
        session: &str,
        server: &str,
        object_id: &Value,
    ) -> Option<ReadReceipt> {
        let key = ReceiptKey {
            session: session.to_owned(),
            server: server.to_owned(),
            object: object_key(object_id),
        };
        self.lookup(&key)
    }

    #[cfg(test)]
    pub(super) fn writes_for(&self, server: &str, object_id: &Value) -> u64 {
        let key = metric_object_key(server, &object_key(object_id));
        self.metrics()
            .writes_by_object
            .get(&key)
            .copied()
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub(super) fn writes_applied_for(&self, server: &str, object_id: &Value) -> u64 {
        let key = metric_object_key(server, &object_key(object_id));
        self.metrics()
            .writes_applied_by_object
            .get(&key)
            .copied()
            .unwrap_or(0)
    }
}

pub(super) fn metric_object_key(server: &str, object_key: &str) -> String {
    format!("{server}:{object_key}")
}

pub(super) fn object_key(value: &Value) -> String {
    match value {
        Value::String(text) => format!("s:{text}"),
        Value::Number(number) => format!("n:{number}"),
        other => format!("j:{}", kiana_json::stringify_canonical_lexical(other)),
    }
}

pub(super) fn stable_id(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.trim().is_empty(),
        Value::Number(_) => true,
        _ => false,
    }
}

fn stable_revision(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.trim().is_empty(),
        Value::Number(_) => true,
        _ => false,
    }
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

pub(super) fn format_time(ms: u64) -> String {
    let ms = i64::try_from(ms).unwrap_or(i64::MAX);
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| format!("{ms}ms"))
}

pub(super) fn sha256_json(value: &Value) -> String {
    kiana_ai::model_catalog::sha256_hex(&kiana_json::stringify_canonical_lexical(value))
}

pub(super) fn render_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => kiana_json::stringify(other),
    }
}

pub(super) fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_owned()
    } else {
        let mut truncated: String = text.chars().take(limit).collect();
        truncated.push('…');
        truncated
    }
}

pub(super) fn pointer_tokens(path: &str) -> Option<Vec<String>> {
    if let Some(rest) = path.strip_prefix('/') {
        if rest.is_empty() {
            return Some(vec![String::new()]);
        }
        let mut tokens = Vec::new();
        for raw in rest.split('/') {
            let mut token = String::new();
            let mut chars = raw.chars();
            while let Some(ch) = chars.next() {
                if ch == '~' {
                    match chars.next() {
                        Some('0') => token.push('~'),
                        Some('1') => token.push('/'),
                        _ => return None,
                    }
                } else {
                    token.push(ch);
                }
            }
            tokens.push(token);
        }
        Some(tokens)
    } else if !path.is_empty() && !path.contains('/') && !path.contains('~') {
        Some(vec![path.to_owned()])
    } else {
        None
    }
}

pub(super) fn escape_pointer(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

pub(super) fn normalize_pointer(path: &str) -> Option<String> {
    pointer_tokens(path).map(|tokens| {
        tokens
            .iter()
            .map(|token| format!("/{}", escape_pointer(token)))
            .collect()
    })
}

fn lookup_token<'a>(value: &'a Value, token: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(token),
        Value::Array(items) => items.get(token.parse::<usize>().ok()?),
        _ => None,
    }
}

pub(super) fn lookup_map_path<'a>(map: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let tokens = pointer_tokens(path)?;
    let first = tokens.first()?;
    let mut current = map.get(first)?;
    for token in &tokens[1..] {
        current = lookup_token(current, token)?;
    }
    Some(current)
}

pub(super) fn read_root(result: &CallToolResult) -> Option<Value> {
    if let Some(value) = &result.structured_content
        && value.is_object()
    {
        return Some(value.clone());
    }
    for block in &result.content {
        if let ContentBlock::Text(text) = block
            && let Ok(value) = kiana_json::parse_native(&text.text)
            && value.is_object()
        {
            return Some(value);
        }
    }
    None
}

pub(super) fn extract_object_id(root: &Value, contract: &WriteContract) -> Option<Value> {
    let value = lookup_map_path(root.as_object()?, &contract.object_id_path)?;
    stable_id(value).then(|| value.clone())
}

pub(super) fn extract_revision(
    result: &CallToolResult,
    root: &Value,
    contract: &WriteContract,
) -> Option<Value> {
    if let Some(field) = &contract.revision.field {
        let value = lookup_map_path(root.as_object()?, field)?;
        return stable_revision(value).then(|| value.clone());
    }
    let header = contract.revision.header.as_deref()?;
    find_header(result, root, header).and_then(|value| stable_revision(&value).then_some(value))
}

fn find_header(result: &CallToolResult, root: &Value, name: &str) -> Option<Value> {
    let mut containers: Vec<&Map<String, Value>> = Vec::new();
    if let Some(map) = root.as_object() {
        containers.push(map);
    }
    if let Some(meta) = &result.meta {
        containers.push(meta);
    }
    containers.push(&result.extra);
    for container in &containers {
        if let Some(Value::Object(headers)) = container.get("headers")
            && let Some((_, value)) = headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            return Some(value.clone());
        }
    }
    for container in &containers {
        if let Some((_, value)) = container
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            return Some(value.clone());
        }
    }
    None
}
