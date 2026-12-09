//! 普通 JSON Schema 的参数强制转换与可选 null 处理。

use std::collections::HashSet;

use serde_json::Value;

use super::check::check_json_schema;
use super::schema::get;
use super::{coerce_primitive_by_type, get_schema_types, is_object_not_array, matches_json_type};

/// `coerceWithJsonSchema(value, schema)`（顺序固定，见 spec §2.2.28）。
///
/// 处理顺序是契约：先 `allOf`，再 `anyOf`/`oneOf`，再按 `type` 做原始类型转换，最后才是
/// 对象/数组的成员递归，所以同时带多个关键字时，后面的步骤看到的是前面转换后的值。
/// `type` 是数组（联合）且值已匹配其中任一类型时跳过原始类型转换，避免把已经合法的值
/// （例如 `["string", "number"]` 下的 `"1"`）强行改成另一种类型。函数只读 `schema`，
/// 入参 `value` 按值传入：对象/数组分支原地改写它并递归，联合分支则为每个候选克隆一份。
pub fn coerce_with_json_schema(value: Value, schema: &Value) -> Value {
    let mut next = value;

    if let Some(Value::Array(all_of)) = get(schema, "allOf") {
        for nested in all_of {
            next = coerce_with_json_schema(next, nested);
        }
    }
    if let Some(Value::Array(any_of)) = get(schema, "anyOf") {
        next = coerce_with_union_schema(next, any_of);
    }
    if let Some(Value::Array(one_of)) = get(schema, "oneOf") {
        next = coerce_with_union_schema(next, one_of);
    }

    let schema_types = get_schema_types(schema);
    let matches_union_member = schema_types.len() > 1
        && schema_types
            .iter()
            .any(|schema_type| matches_json_type(&next, schema_type));
    if !schema_types.is_empty() && !matches_union_member {
        for schema_type in &schema_types {
            let candidate = coerce_primitive_by_type(next.clone(), schema_type);
            if !kiana_json::js_string::js_strict_equal(&candidate, &next) {
                next = candidate;
                break;
            }
        }
    }

    let includes_object = schema_types
        .iter()
        .any(|schema_type| schema_type == "object");
    if includes_object && is_object_not_array(&next) {
        apply_schema_object_coercion(&mut next, schema);
    }
    let includes_array = schema_types
        .iter()
        .any(|schema_type| schema_type == "array");
    if includes_array && next.is_array() {
        apply_schema_array_coercion(&mut next, schema);
    }
    next
}

/// `coerceWithUnionSchema(value, schemas)`：先原值、再逐个 `structuredClone` + 强转。
fn coerce_with_union_schema(value: Value, schemas: &[Value]) -> Value {
    for schema in schemas {
        if check_json_schema(schema, &value) {
            return value;
        }
    }
    for schema in schemas {
        let candidate = value.clone();
        let coerced = coerce_with_json_schema(candidate, schema);
        if check_json_schema(schema, &coerced) {
            return coerced;
        }
    }
    value
}

/// `applySchemaObjectCoercion(value, schema)`：`properties` 已有的键，再 `additionalProperties`
/// 里不在 `properties` 键集合中的键。
fn apply_schema_object_coercion(value: &mut Value, schema: &Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    let properties = get(schema, "properties").and_then(Value::as_object);
    if let Some(properties) = properties {
        let defined_keys: HashSet<&String> = properties.keys().collect();
        for (key, property_schema) in properties {
            if let Some(current) = object.get_mut(key) {
                *current = coerce_with_json_schema(std::mem::take(current), property_schema);
            }
        }
        let _ = defined_keys;
    }
    if let Some(additional) = get(schema, "additionalProperties")
        && additional.is_object()
    {
        let defined: HashSet<String> = properties
            .map(|properties| properties.keys().cloned().collect())
            .unwrap_or_default();
        for (key, property_value) in object.iter_mut() {
            if defined.contains(key) {
                continue;
            }
            *property_value = coerce_with_json_schema(std::mem::take(property_value), additional);
        }
    }
}

/// `applySchemaArrayCoercion(value, schema)`：元组按索引（缺位跳过），数组对全部元素。
fn apply_schema_array_coercion(value: &mut Value, schema: &Value) {
    let Some(items) = value.as_array_mut() else {
        return;
    };
    if let Some(Value::Array(tuple)) = get(schema, "items") {
        for (index, item) in items.iter_mut().enumerate() {
            if let Some(item_schema) = tuple.get(index) {
                *item = coerce_with_json_schema(std::mem::take(item), item_schema);
            }
        }
        return;
    }
    if let Some(item_schema) = get(schema, "items")
        && item_schema.is_object()
    {
        for item in items.iter_mut() {
            *item = coerce_with_json_schema(std::mem::take(item), item_schema);
        }
    }
}

/// `normalizeOptionalNulls(value, schema)`：把“可选字段显式 null”变成“缺省”。
///
/// 删除条件（全部满足）：键存在、值为 `null`、键不在当前对象的 `required` 里、
/// `propertySchema.$ref` 不是字符串、子 schema 校验 `null` **失败**。
///
/// 只遍历 schema 的 `properties` 直接声明的键；数组按 `items`（元组按位、其余逐元素）递归，
/// 标量原样返回。函数原地修改 `value`，没有返回值，也不做 schema 合法性检查。
///
/// 已知差异：属性子 schema 含非法 `pattern` 时，TS 的 `getSubSchemaValidator` 在 `Compile`
/// 抛错时返回 `undefined`，`undefined === false` 为 false，null 会保留；本实现没有
/// `Compile` 步骤，`check_json_schema(property_schema, Null)` 按常规规则判定（例如
/// `type: "string"` 会拒绝 null），于是 null 被删除。该差异只在 schema 自身非法时出现，
/// [`validate_tool_arguments`](super::validate_tool_arguments) 随后会因非法 pattern 报错（见 `validate_schema_patterns`），
/// 不会静默接受参数。
pub fn normalize_optional_nulls(value: &mut Value, schema: &Value) {
    if value.is_array() {
        let items_len = value.as_array().map(Vec::len).unwrap_or(0);
        if let Some(Value::Array(tuple)) = get(schema, "items") {
            let Some(array) = value.as_array_mut() else {
                return;
            };
            for index in 0..items_len {
                if let Some(item_schema) = tuple.get(index) {
                    let Some(item) = array.get_mut(index) else {
                        continue;
                    };
                    normalize_optional_nulls(item, item_schema);
                }
            }
        } else if let Some(item_schema) = get(schema, "items") {
            let Some(array) = value.as_array_mut() else {
                return;
            };
            for item in array.iter_mut() {
                normalize_optional_nulls(item, item_schema);
            }
        }
        return;
    }
    if !value.is_object() {
        return;
    }
    let Some(properties) = get(schema, "properties").and_then(Value::as_object) else {
        return;
    };
    let required: HashSet<String> = match get(schema, "required") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        _ => HashSet::new(),
    };
    let Some(object) = value.as_object_mut() else {
        return;
    };
    for (key, property_schema) in properties {
        if !object.contains_key(key) {
            continue;
        }
        let is_null = object.get(key).is_some_and(Value::is_null);
        let has_ref = matches!(get(property_schema, "$ref"), Some(Value::String(_)));
        if is_null
            && !required.contains(key)
            && !has_ref
            && !check_json_schema(property_schema, &Value::Null)
        {
            object.shift_remove(key);
        } else if let Some(current) = object.get_mut(key) {
            normalize_optional_nulls(current, property_schema);
        }
    }
}
