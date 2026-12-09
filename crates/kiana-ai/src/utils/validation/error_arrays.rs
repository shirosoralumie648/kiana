//! 数组关键字的错误收集。

use serde_json::Value;

use super::ValidationError;
use super::check::check_schema;
use super::context::{Context, push_checked};
use super::errors::error_schema;
use super::number_value;
use super::references::RefFrame;
use super::schema::{get, is_contains};

/// `ErrorItems`。
pub(super) fn error_items(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(items_schema) = get(schema, "items") else {
        return true;
    };
    let Some(items) = value.as_array() else {
        return true;
    };
    let mut result = true;
    match items_schema {
        Value::Array(tuple)
            if tuple
                .iter()
                .all(|item| item.is_object() || item.is_boolean()) =>
        {
            for (index, item_schema) in tuple.iter().enumerate() {
                let Some(item) = items.get(index) else {
                    continue;
                };
                let next_instance_path = format!("{instance_path}/{index}");
                let ok = push_checked(context, |context| {
                    error_schema(item_schema, &next_instance_path, item, context, frame)
                });
                if ok {
                    context.add_index(index);
                } else {
                    result = false;
                }
            }
        }
        Value::Object(_) | Value::Bool(_) => {
            let offset = get(schema, "prefixItems")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            for (index, item) in items.iter().enumerate().skip(offset) {
                let next_instance_path = format!("{instance_path}/{index}");
                let ok = push_checked(context, |context| {
                    error_schema(items_schema, &next_instance_path, item, context, frame)
                });
                if ok {
                    context.add_index(index);
                } else {
                    result = false;
                }
            }
        }
        _ => {}
    }
    result
}

/// `ErrorPrefixItems`。
pub(super) fn error_prefix_items(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(Value::Array(prefix_items)) = get(schema, "prefixItems") else {
        return true;
    };
    if !prefix_items
        .iter()
        .all(|item| item.is_object() || item.is_boolean())
    {
        return true;
    }
    let Some(items) = value.as_array() else {
        return true;
    };
    if items.is_empty() {
        return true;
    }
    let mut result = true;
    for (index, item_schema) in prefix_items.iter().enumerate() {
        let Some(item) = items.get(index) else {
            continue;
        };
        let next_instance_path = format!("{instance_path}/{index}");
        let ok = push_checked(context, |context| {
            error_schema(item_schema, &next_instance_path, item, context, frame)
        });
        if ok {
            context.add_index(index);
        } else {
            result = false;
        }
    }
    result
}

/// `ErrorAdditionalItems`。
pub(super) fn error_additional_items(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(Value::Array(tuple)) = get(schema, "items") else {
        return true;
    };
    if !tuple
        .iter()
        .all(|item| item.is_object() || item.is_boolean())
    {
        return true;
    }
    let Some(additional) = get(schema, "additionalItems") else {
        return true;
    };
    if !(additional.is_object() || additional.is_boolean()) {
        return true;
    }
    let Some(items) = value.as_array() else {
        return true;
    };
    let mut result = true;
    for (index, item) in items.iter().enumerate() {
        if index < tuple.len() {
            continue;
        }
        let next_instance_path = format!("{instance_path}/{index}");
        let ok = push_checked(context, |context| {
            error_schema(additional, &next_instance_path, item, context, frame)
        });
        if ok {
            context.add_index(index);
        } else {
            result = false;
        }
        // typebox 的 `ErrorAdditionalItems` 用 `G.Every`（短路），首个失败后不再检查后续元素。
        if !ok {
            break;
        }
    }
    result
}

/// `ErrorMinItems` / `ErrorMaxItems`。
pub(super) fn error_item_limit(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    keyword: &str,
    is_min: bool,
) -> bool {
    let Some(Value::Number(limit)) = get(schema, keyword) else {
        return true;
    };
    let Some(limit_value) = limit.as_f64() else {
        return true;
    };
    let count = value.as_array().map_or(0, Vec::len) as f64;
    let ok = if is_min {
        count >= limit_value
    } else {
        count <= limit_value
    };
    if ok {
        return true;
    }
    context.add_error(ValidationError::new(
        keyword,
        instance_path.to_string(),
        serde_json::json!({ "limit": limit.clone() }),
    ));
    false
}

/// `ErrorUniqueItems`：`params.duplicateItems` 是**重复项的下标**。
pub(super) fn error_unique_items(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
) -> bool {
    let Some(Value::Bool(enabled)) = get(schema, "uniqueItems") else {
        return true;
    };
    if !*enabled {
        return true;
    }
    let Some(items) = value.as_array() else {
        return true;
    };
    let mut duplicates: Vec<Value> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if items[..index]
            .iter()
            .any(|previous| kiana_json::js_object::deep_equal(previous, item))
        {
            duplicates.push(Value::from(index));
        }
    }
    if duplicates.is_empty() {
        return true;
    }
    context.add_error(ValidationError::new(
        "uniqueItems",
        instance_path.to_string(),
        serde_json::json!({ "duplicateItems": duplicates }),
    ));
    false
}

/// `ErrorContains`：`params = {minContains: 1}`；`minContains: 0` 时本关键字被跳过。
pub(super) fn error_contains(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    if !is_contains(schema) {
        return true;
    }
    if get(schema, "minContains").and_then(Value::as_f64) == Some(0.0) {
        return true;
    }
    let Some(contains) = get(schema, "contains") else {
        return true;
    };
    let Some(items) = value.as_array() else {
        return true;
    };
    // `CheckContains`：空数组直接失败（`SomeAll` 不执行，也就不记录下标）。
    if !items.is_empty() {
        let mut matched = false;
        for (index, item) in items.iter().enumerate() {
            if check_schema(contains, item, frame, context) {
                context.add_index(index);
                matched = true;
            }
        }
        if matched {
            return true;
        }
    }
    context.add_error(ValidationError::new(
        "contains",
        instance_path.to_string(),
        serde_json::json!({ "minContains": 1 }),
    ));
    false
}

/// `ErrorMaxContains`：`params = {minContains: minContains ?? 1, maxContains}`。
///
/// 与 `contains` 不同，`minContains: 0` **不会**禁用本关键字。
pub(super) fn error_max_contains(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(max) = get(schema, "maxContains") else {
        return true;
    };
    if !is_contains(schema) {
        return true;
    }
    let Some(max) = max.as_f64() else {
        return true;
    };
    let Some(contains) = get(schema, "contains") else {
        return true;
    };
    let Some(items) = value.as_array() else {
        return true;
    };
    let mut count = 0usize;
    for item in items {
        if check_schema(contains, item, frame, context) {
            count += 1;
        }
    }
    if count as f64 <= max {
        return true;
    }
    let min_contains = get(schema, "minContains")
        .and_then(Value::as_f64)
        .map_or(Value::from(1), number_value);
    context.add_error(ValidationError::new(
        "contains",
        instance_path.to_string(),
        serde_json::json!({ "minContains": min_contains, "maxContains": number_value(max) }),
    ));
    false
}

/// `ErrorMinContains`：`params = {minContains}`（匹配项的下标全部记录为已求值）。
pub(super) fn error_min_contains(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(min) = get(schema, "minContains") else {
        return true;
    };
    if !is_contains(schema) {
        return true;
    }
    let Some(min) = min.as_f64() else {
        return true;
    };
    let Some(contains) = get(schema, "contains") else {
        return true;
    };
    let Some(items) = value.as_array() else {
        return true;
    };
    let mut count = 0usize;
    for (index, item) in items.iter().enumerate() {
        if check_schema(contains, item, frame, context) {
            context.add_index(index);
            count += 1;
        }
    }
    if count as f64 >= min {
        return true;
    }
    context.add_error(ValidationError::new(
        "contains",
        instance_path.to_string(),
        serde_json::json!({ "minContains": number_value(min) }),
    ));
    false
}

/// `ErrorUnevaluatedItems`：已求值的下标（`items`/`prefixItems`/`contains` 等）不再校验。
pub(super) fn error_unevaluated_items(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(unevaluated) = get(schema, "unevaluatedItems") else {
        return true;
    };
    if !(unevaluated.is_object() || unevaluated.is_boolean()) {
        return true;
    }
    let Some(items) = value.as_array() else {
        return true;
    };
    let mut unevaluated_items: Vec<Value> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if context.indices().contains(&index) {
            continue;
        }
        // 子 schema 的错误落在一个丢弃的上下文里，只把“已求值”记到外层。
        let mut local = Context::new();
        if error_schema(unevaluated, instance_path, item, &mut local, frame) {
            context.add_index(index);
        } else {
            unevaluated_items.push(Value::from(index));
        }
    }
    if unevaluated_items.is_empty() {
        return true;
    }
    context.add_error(ValidationError::new(
        "unevaluatedItems",
        instance_path.to_string(),
        serde_json::json!({ "unevaluatedItems": unevaluated_items }),
    ));
    false
}
