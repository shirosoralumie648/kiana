//! JSON Schema 视图与检查、诊断共用的关键字助手。

use serde_json::Value;

/// `typeof value === "object" && value !== null && !Array.isArray(value)`。
pub(crate) fn is_object_not_array(value: &Value) -> bool {
    value.is_object()
}

/// `schema[key]`；非对象时 `undefined`。
pub(super) fn get<'a>(schema: &'a Value, key: &str) -> Option<&'a Value> {
    schema.as_object().and_then(|map| map.get(key))
}

/// `getSchemaTypes(schema)`：`type` 是 string -> `[type]`；数组 -> 过滤字符串；否则 `[]`。
pub(crate) fn get_schema_types(schema: &Value) -> Vec<String> {
    match get(schema, "type") {
        Some(Value::String(text)) => vec![text.clone()],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// `matchesJsonType(value, type)`。
pub(crate) fn matches_json_type(value: &Value, schema_type: &str) -> bool {
    match schema_type {
        "number" => value.is_number(),
        "integer" => value
            .as_f64()
            .is_some_and(kiana_json::js_num::is_js_integer),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "null" => value.is_null(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => false,
    }
}

/// `HasPropertyKey`：JSON 只有自有键（没有原型链）。
pub(super) fn has_property_key(object: &Value, key: &str) -> bool {
    object.as_object().is_some_and(|map| map.contains_key(key))
}

/// `IsRequired`：`required` 是字符串数组。
///
/// 缺失或形状不对（含非字符串元素）时返回 `None`，调用方据此整体跳过 `required` 检查，
/// 而不是把它当作“所有键都缺失”。
pub(super) fn required_keys(schema: &Value) -> Option<Vec<String>> {
    match get(schema, "required") {
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => Some(
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
        ),
        _ => None,
    }
}

/// `IsContains`：`contains` 关键字存在且是 schema。
pub(super) fn is_contains(schema: &Value) -> bool {
    get(schema, "contains").is_some_and(|contains| contains.is_object() || contains.is_boolean())
}

/// `G.Entries(value)` 的等价物：对象按下标插入顺序，数组用 `"0".."n"` 作为键。
pub(super) fn object_entries(value: &Value) -> Vec<(String, &Value)> {
    match value {
        Value::Object(map) => map.iter().map(|(key, item)| (key.clone(), item)).collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, item)| (index.to_string(), item))
            .collect(),
        _ => Vec::new(),
    }
}
