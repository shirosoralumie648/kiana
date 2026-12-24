//! 共享的 MCP 工具输入/输出契约结构化规范化。
//!
//! 供契约指纹与 `tool_search` 的审定样例比较复用：JSON 对象键序不影响契约，数组顺序
//! 必须保留；schema 的 `title`、`description` 与 `$comment` 只影响显示，不改变接受的
//! 值或返回的结构。

use serde_json::Value;

/// 原地规范化一份 JSON Schema，使其可用于语义比较。
///
/// 递归对象会按键排序；数组顺序保持不变；schema 的显示字段
/// `title`、`description`、`$comment` 会被移除。
pub(crate) fn normalize_schema(value: &mut Value) {
    fn normalize_data(value: &mut Value) {
        match value {
            Value::Object(object) => {
                for child in object.values_mut() {
                    normalize_data(child);
                }
                object.sort_keys();
            }
            Value::Array(items) => items.iter_mut().for_each(normalize_data),
            _ => {}
        }
    }

    match value {
        Value::Object(object) => {
            for annotation in ["title", "description", "$comment"] {
                object.remove(annotation);
            }
            for (key, child) in object.iter_mut() {
                match key.as_str() {
                    "properties" | "patternProperties" | "$defs" | "definitions"
                    | "dependentSchemas" | "dependencies" => {
                        if let Value::Object(entries) = child {
                            for entry in entries.values_mut() {
                                normalize_schema(entry);
                            }
                            entries.sort_keys();
                        } else {
                            normalize_data(child);
                        }
                    }
                    "items"
                    | "prefixItems"
                    | "additionalItems"
                    | "additionalProperties"
                    | "contains"
                    | "allOf"
                    | "anyOf"
                    | "oneOf"
                    | "not"
                    | "if"
                    | "then"
                    | "else"
                    | "propertyNames"
                    | "unevaluatedItems"
                    | "unevaluatedProperties"
                    | "contentSchema" => normalize_schema(child),
                    _ => normalize_data(child),
                }
            }
            object.sort_keys();
        }
        Value::Array(items) => items.iter_mut().for_each(normalize_schema),
        _ => {}
    }
}
