//! 固定 `read` 工具参数声明和只倒序 `properties` 键的变体（#375）。
//!
//! 两份声明只差 `properties` 键的排列顺序；字段类型、说明、默认值和 `required`
//! 必须逐项相同。请求转换测试用它们检查转换后还能不能看出两种顺序。

use kiana_ai::types::{ConstrainedSampling, ConstrainedSamplingConfig, StrictMode, Tool};
use serde_json::{Map, Value, json};

/// 原始 `properties` 键顺序（与 `read_parameters_schema()` 一致）。
pub const PROPERTY_ORDER: [&str; 8] = [
    "path",
    "offset",
    "limit",
    "previewVersion",
    "byteStart",
    "byteEnd",
    "pages",
    "pdfImage",
];

/// 固定的 `read` 参数声明文案。
pub fn read_parameters() -> Value {
    json!({
        "type": "object",
        "required": ["path"],
        "properties": {
            "path": { "type": "string", "description": "Path to the file to read (relative to the project root or absolute)" },
            "offset": { "type": "number", "description": "Line number to start reading from (1-indexed)" },
            "limit": { "type": "number", "description": "Maximum number of lines to read" },
            "previewVersion": { "type": "string", "description": "Local preview version from a folded range hint. Pass unchanged with offset and limit." },
            "byteStart": { "type": "number", "description": "Start byte offset within the selected line (0-based, inclusive). Requires offset, limit=1, and byteEnd." },
            "byteEnd": { "type": "number", "description": "End byte offset within the selected line (0-based, exclusive). Requires offset, limit=1, and byteStart." },
            "pages": { "type": "string", "description": "Page range for PDF files only (e.g. \"5\", \"1-5\", or \"3-\"). Maximum 20 pages per read." },
            "pdfImage": { "type": "boolean", "description": "Render the explicitly selected PDF pages as images to inspect charts, colors, or layout." }
        }
    })
}

/// 只把顶层 `properties` 的键顺序倒过来，其它内容原样复制。
pub fn reversed_properties(schema: &Value) -> Value {
    let mut reordered = schema.clone();
    let properties = reordered
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties object");
    let mut entries: Vec<(String, Value)> = properties
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    entries.reverse();
    let reversed: Map<String, Value> = entries.into_iter().collect();
    reordered
        .as_object_mut()
        .expect("schema object")
        .insert("properties".into(), Value::Object(reversed));
    reordered
}

/// 构造带 `read` 默认受限采样（`json_schema` / `prefer`）的工具。
pub fn read_tool(parameters: Value) -> Tool {
    Tool {
        name: "read".into(),
        description: "Read a file".into(),
        parameters,
        constrained_sampling: Some(ConstrainedSampling::Config(
            ConstrainedSamplingConfig::JsonSchema {
                strict: StrictMode::Prefer,
            },
        )),
    }
}

/// 取出某个 schema 对象的 `properties` 键顺序。
pub fn property_keys(value: &Value) -> Vec<String> {
    value
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties object")
        .keys()
        .cloned()
        .collect()
}

/// 原始键顺序和倒序后的键顺序。
pub fn expected_property_orders() -> (Vec<String>, Vec<String>) {
    let original: Vec<String> = PROPERTY_ORDER
        .iter()
        .map(|key| (*key).to_string())
        .collect();
    let reversed = original.iter().rev().cloned().collect();
    (original, reversed)
}
