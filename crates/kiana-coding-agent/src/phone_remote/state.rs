//! 手机面板的文档快照与增量。
//!
//! 手机网页只认这 8 个字段，字段名和云端转发的中继帧一样是 snake_case。

use serde_json::{Value, json};

pub const FIELDS: [&str; 8] = [
    "title",
    "state",
    "model",
    "permission",
    "messages",
    "todos",
    "approvals",
    "tools",
];

/// 一片快照最多多少字节的 JSON 文本。手机网页按 total ≤ 64 校验。
pub const SNAPSHOT_CHUNK_BYTES: usize = 16 * 1024;

/// 一次 delta 的明文上限；超过就改发完整快照，免得密文超出单帧 48 KiB 上限。
pub const DELTA_MAX_BYTES: usize = 32 * 1024;

pub fn empty_doc() -> Value {
    json!({
        "title": "",
        "state": "idle",
        "model": null,
        "permission": null,
        "messages": [],
        "todos": [],
        "approvals": [],
        "tools": [],
    })
}

/// 把快照切成手机网页能收的 `snapshot-part` 帧。按字节切，不切坏多字节字符。
pub fn snapshot_parts(doc: &Value, id: &str) -> Vec<Value> {
    let text = kiana_json::stringify_native(doc);
    let chunk = SNAPSHOT_CHUNK_BYTES.max(text.len().div_ceil(64));
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = (start + chunk).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        ranges.push((start, end));
        start = end;
    }
    if ranges.is_empty() {
        return vec![json!({
            "type": "snapshot-part",
            "id": id,
            "index": 0,
            "total": 1,
            "data": "",
        })];
    }
    let total = ranges.len();
    ranges
        .iter()
        .enumerate()
        .map(|(index, (start, end))| {
            json!({
                "type": "snapshot-part",
                "id": id,
                "index": index,
                "total": total,
                "data": &text[*start..*end],
            })
        })
        .collect()
}

/// 只带有变化字段的补丁；一模一样时返回 None。
pub fn diff(prev: &Value, next: &Value) -> Option<Value> {
    let mut patch = serde_json::Map::new();
    for field in FIELDS {
        if prev.get(field) != next.get(field)
            && let Some(value) = next.get(field)
        {
            patch.insert(field.to_string(), value.clone());
        }
    }
    if patch.is_empty() {
        None
    } else {
        Some(Value::Object(patch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_parts_join_back_to_the_document() {
        let mut doc = empty_doc();
        doc["title"] = json!("示例");
        doc["messages"] = json!([{"role": "user", "text": "你好"}]);
        let parts = snapshot_parts(&doc, "abc");
        assert!(parts.len() >= 1);
        let joined: String = parts
            .iter()
            .map(|part| part["data"].as_str().unwrap_or(""))
            .collect();
        let parsed: Value = kiana_json::parse(&joined).unwrap();
        assert_eq!(parsed, doc);
        for (index, part) in parts.iter().enumerate() {
            assert_eq!(part["index"], json!(index));
            assert_eq!(part["total"], json!(parts.len()));
            assert_eq!(part["type"], json!("snapshot-part"));
        }
    }

    #[test]
    fn snapshot_parts_split_on_byte_budget_and_char_boundaries() {
        let mut doc = empty_doc();
        doc["messages"] = json!([{"role": "user", "text": "汉".repeat(30_000)}]);
        let text = kiana_json::stringify_native(&doc);
        let parts = snapshot_parts(&doc, "big");
        assert!(parts.len() > 1 && parts.len() <= 64);
        let joined: String = parts
            .iter()
            .map(|part| part["data"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(joined, text);
        for part in &parts {
            let data = part["data"].as_str().unwrap_or("");
            assert!(data.len() <= SNAPSHOT_CHUNK_BYTES.max(text.len().div_ceil(64)));
        }
    }

    #[test]
    fn diff_keeps_only_changed_fields() {
        let mut a = empty_doc();
        let b = empty_doc();
        assert!(diff(&a, &b).is_none());
        a["state"] = json!("busy");
        let patch = diff(&b, &a).unwrap();
        assert_eq!(patch, json!({"state": "busy"}));
    }

    #[test]
    fn diff_keeps_tools_only_change() {
        let a = empty_doc();
        let mut b = empty_doc();
        b["tools"] = json!([{"title": "读文件", "state": "进行中"}]);
        let patch = diff(&a, &b).unwrap();
        assert_eq!(
            patch,
            json!({"tools": [{"title": "读文件", "state": "进行中"}]})
        );
    }
}
