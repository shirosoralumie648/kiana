//! 写合同相关的中文提示与字段差异。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::contract::WriteContract;
use super::guard::WriteCall;
use super::receipts::{
    ReadReceipt, escape_pointer, format_time, normalize_pointer, render_value, truncate_chars,
};

pub(super) const MAX_DIFF_ENTRIES: usize = 50;
const MAX_DIFF_VALUE_CHARS: usize = 400;

pub(super) fn refusal_message(
    contract: &WriteContract,
    reason: &str,
    object_id: Option<&Value>,
    receipt: Option<&ReadReceipt>,
) -> String {
    let id = object_id
        .map(render_value)
        .unwrap_or_else(|| "(未知)".to_owned());
    match reason {
        "missing_or_invalid_object_id" => format!(
            "写入被拦截：参数 \"{}\" 必须是有效的对象 ID（非空字符串或数字）。未发送写入请求。",
            contract.write_object_argument
        ),
        "missing_read_receipt" => format!(
            "写入被拦截：没有找到对象 {id} 的已验证读取回执。请先调用读工具 \"{}\" 读取该对象，再基于读取结果写入。未发送写入请求。",
            contract.read_tool
        ),
        "stale_read_receipt" => {
            let stale_reason = receipt
                .and_then(|receipt| receipt.stale_reason.as_deref())
                .unwrap_or("unknown");
            let version = receipt
                .map(|receipt| render_value(&receipt.revision))
                .unwrap_or_else(|| "?".to_owned());
            format!(
                "写入被拦截：对象 {id} 的读取回执（版本 {version}）已过期（{stale_reason}）。请先重新读取该对象，再写入。未发送写入请求。"
            )
        }
        other => format!("写入被拦截：{other}。未发送写入请求。"),
    }
}

fn refresh_failure_text(contract: &WriteContract, reason: &str, read_tool: Option<&str>) -> String {
    match reason {
        "missing_object_id" => "写入参数缺少对象 ID".to_owned(),
        "missing_previous_receipt" => "找不到旧的读取回执".to_owned(),
        "read_tool_unavailable" => format!(
            "读取工具 \"{}\" 当前不可用",
            read_tool.unwrap_or(&contract.read_tool)
        ),
        "read_failed" => "读取工具返回错误".to_owned(),
        "read_timeout" => format!("读取超时（{} ms）", contract.refresh_timeout_ms),
        "missing_new_receipt" => "重读结果没有产生新的读取回执".to_owned(),
        "new_receipt_stale" => "重读结果缺少可用的版本信息".to_owned(),
        "revision_unchanged" => "重读得到的版本没有变化".to_owned(),
        other => other.to_owned(),
    }
}

pub(super) fn conflict_failure_message(
    contract: &WriteContract,
    call: &WriteCall,
    matched: &str,
    reason: &str,
    latency_ms: u64,
    read_tool: Option<&str>,
) -> String {
    let id = call
        .object_id
        .as_ref()
        .map(render_value)
        .unwrap_or_else(|| "(未知)".to_owned());
    let reason_text = refresh_failure_text(contract, reason, read_tool);
    format!(
        "写入冲突（{matched}），但自动重读失败：{reason_text}（耗时 {latency_ms} ms）。对象 {id} 的旧写入未重发；旧读取回执仍保留但已标记为过期，不会再用旧版本写入。请检查读取工具或稍后重新读取该对象，再基于新版本重新起草并确认写入。"
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn conflict_success_message(
    contract: &WriteContract,
    call: &WriteCall,
    old: &ReadReceipt,
    new: &ReadReceipt,
    matched: &str,
    latency_ms: u64,
    write_call_id: &str,
    diff: &DiffResult,
) -> String {
    let id = call
        .object_id
        .as_ref()
        .map(render_value)
        .unwrap_or_else(|| "(未知)".to_owned());
    let mut text = format!(
        "写入冲突：{matched}。对象 {id} 的读取版本 {}（读于 {}）已落后于服务端当前版本 {}（重读于 {}）。\n旧写入未重发；已自动重读 1 次（耗时 {latency_ms} ms，读工具 \"{}\"，写调用 {write_call_id}）。\n",
        render_value(&old.revision),
        format_time(old.read_at_ms),
        render_value(&new.revision),
        format_time(new.read_at_ms),
        contract.read_tool,
    );
    if diff.content_same {
        text.push_str("差异：内容未变化，仅版本前进。\n");
    } else if diff.entries.is_empty() {
        text.push_str("差异：未能列出字段差异（结果哈希不同）。\n");
    } else {
        text.push_str("差异（旧 → 新）：\n");
        for entry in &diff.entries {
            let path = entry["path"].as_str().unwrap_or("?");
            let kind = entry["kind"].as_str().unwrap_or("changed");
            let old_value = render_value(&entry["old"]);
            let new_value = render_value(&entry["new"]);
            match kind {
                "added" => text.push_str(&format!("+ {path}: {new_value}\n")),
                "removed" => text.push_str(&format!("- {path}: {old_value}\n")),
                _ => text.push_str(&format!("~ {path}: {old_value} → {new_value}\n")),
            }
        }
        if diff.truncated {
            text.push_str(&format!(
                "（差异超过 {MAX_DIFF_ENTRIES} 条，仅显示前 {MAX_DIFF_ENTRIES} 条）\n"
            ));
        }
    }
    text.push_str(&format!(
        "请基于新版本 {} 重新起草修改，并按原有确认流程重新确认后再发送条件写。",
        render_value(&new.revision)
    ));
    text
}

pub(super) struct DiffResult {
    pub(super) content_same: bool,
    pub(super) truncated: bool,
    pub(super) entries: Vec<Value>,
}

pub(super) fn build_diff(old: &Value, new: &Value, contract: &WriteContract) -> DiffResult {
    let old_flat = flatten(old, contract);
    let new_flat = flatten(new, contract);
    let content_same = old_flat == new_flat;
    let paths: BTreeSet<&String> = old_flat.keys().chain(new_flat.keys()).collect();
    let mut entries = Vec::new();
    let mut truncated = false;
    for path in paths {
        match (old_flat.get(path), new_flat.get(path)) {
            (Some(left), Some(right)) if left == right => continue,
            (Some(left), Some(right)) => {
                if entries.len() >= MAX_DIFF_ENTRIES {
                    truncated = true;
                    break;
                }
                entries.push(json!({
                    "path": path,
                    "kind": "changed",
                    "old": truncate_value(left),
                    "new": truncate_value(right),
                }));
            }
            (Some(left), None) => {
                if entries.len() >= MAX_DIFF_ENTRIES {
                    truncated = true;
                    break;
                }
                entries.push(json!({
                    "path": path,
                    "kind": "removed",
                    "old": truncate_value(left),
                    "new": Value::Null,
                }));
            }
            (None, Some(right)) => {
                if entries.len() >= MAX_DIFF_ENTRIES {
                    truncated = true;
                    break;
                }
                entries.push(json!({
                    "path": path,
                    "kind": "added",
                    "old": Value::Null,
                    "new": truncate_value(right),
                }));
            }
            (None, None) => {}
        }
    }
    DiffResult {
        content_same,
        truncated,
        entries,
    }
}

fn flatten(value: &Value, contract: &WriteContract) -> BTreeMap<String, Value> {
    let mut leaves = BTreeMap::new();
    flatten_into(value, "", &mut leaves, contract);
    leaves
}

fn flatten_into(
    value: &Value,
    path: &str,
    leaves: &mut BTreeMap<String, Value>,
    contract: &WriteContract,
) {
    match value {
        Value::Object(object) if !object.is_empty() => {
            for (key, child) in object {
                let child_path = format!("{path}/{}", escape_pointer(key));
                flatten_into(child, &child_path, leaves, contract);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            for (index, child) in items.iter().enumerate() {
                let child_path = format!("{path}/{index}");
                flatten_into(child, &child_path, leaves, contract);
            }
        }
        leaf => {
            let leaf_path = if path.is_empty() { "/" } else { path };
            if is_ignored_diff_path(leaf_path, contract) {
                return;
            }
            leaves.insert(leaf_path.to_owned(), leaf.clone());
        }
    }
}

fn is_ignored_diff_path(path: &str, contract: &WriteContract) -> bool {
    if let Some(field) = &contract.revision.field
        && normalize_pointer(field).is_some_and(|revision| revision == path)
    {
        return true;
    }
    if let Some(header) = &contract.revision.header {
        let header = header.trim();
        if path == "/headers" || path.starts_with("/headers/") {
            return true;
        }
        if path
            .rsplit('/')
            .next()
            .is_some_and(|segment| segment.eq_ignore_ascii_case(header))
        {
            return true;
        }
    }
    false
}

fn truncate_value(value: &Value) -> Value {
    match value {
        Value::String(text) if text.chars().count() > MAX_DIFF_VALUE_CHARS => {
            Value::String(truncate_chars(text, MAX_DIFF_VALUE_CHARS))
        }
        Value::String(text) => Value::String(text.clone()),
        other => {
            let rendered = kiana_json::stringify(other);
            if rendered.chars().count() > MAX_DIFF_VALUE_CHARS {
                Value::String(truncate_chars(&rendered, MAX_DIFF_VALUE_CHARS))
            } else {
                other.clone()
            }
        }
    }
}
