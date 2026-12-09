//! 数组关键字的布尔校验。

use serde_json::Value;

use super::check::check_schema;
use super::context::{Context, push_checked};
use super::references::RefFrame;
use super::schema::{get, is_contains};

/// `CheckAdditionalItems`（仅对元组 `items` 生效）。
pub(super) fn check_additional_items(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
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
    items.iter().enumerate().all(|(index, item)| {
        if index < tuple.len() {
            return true;
        }
        let ok = push_checked(context, |context| {
            check_schema(additional, item, frame, context)
        });
        if ok {
            context.add_index(index);
        }
        ok
    })
}

/// `CheckItems`（元组逐位、数组逐元素）。
pub(super) fn check_items(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    let Some(items_schema) = get(schema, "items") else {
        return true;
    };
    let Some(items) = value.as_array() else {
        return true;
    };
    match items_schema {
        Value::Array(tuple)
            if tuple
                .iter()
                .all(|item| item.is_object() || item.is_boolean()) =>
        {
            tuple.iter().enumerate().all(|(index, item_schema)| {
                let Some(item) = items.get(index) else {
                    return true;
                };
                let ok = push_checked(context, |context| {
                    check_schema(item_schema, item, frame, context)
                });
                if ok {
                    context.add_index(index);
                }
                ok
            })
        }
        Value::Object(_) | Value::Bool(_) => {
            let offset = get(schema, "prefixItems")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            items.iter().enumerate().skip(offset).all(|(index, item)| {
                let ok = push_checked(context, |context| {
                    check_schema(items_schema, item, frame, context)
                });
                if ok {
                    context.add_index(index);
                }
                ok
            })
        }
        _ => true,
    }
}

/// `CheckPrefixItems`。
pub(super) fn check_prefix_items(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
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
    prefix_items.iter().enumerate().all(|(index, item_schema)| {
        let Some(item) = items.get(index) else {
            return true;
        };
        let ok = push_checked(context, |context| {
            check_schema(item_schema, item, frame, context)
        });
        if ok {
            context.add_index(index);
        }
        ok
    })
}

/// `CheckMinItems` / `CheckMaxItems`。
pub(super) fn check_items_count(schema: &Value, value: &Value) -> bool {
    let Some(items) = value.as_array() else {
        return true;
    };
    for (keyword, is_min) in [("maxItems", false), ("minItems", true)] {
        let Some(Value::Number(limit)) = get(schema, keyword) else {
            continue;
        };
        let Some(limit) = limit.as_f64() else {
            continue;
        };
        let count = items.len() as f64;
        let ok = if is_min {
            count >= limit
        } else {
            count <= limit
        };
        if !ok {
            return false;
        }
    }
    true
}

/// `CheckUniqueItems`（`Hashing.Hash` 的等价物：结构等价）。
///
/// 实现是逐对深比较：对每个元素检查它是否等于任一前驱，最坏 O(n²) 次深比较。TS 侧用哈希
/// 去重；这里没有哈希表，大数组上的代价不同，不要把它当作查重哈希。
pub(super) fn check_unique_items(schema: &Value, value: &Value) -> bool {
    let Some(Value::Bool(enabled)) = get(schema, "uniqueItems") else {
        return true;
    };
    if !*enabled {
        return true;
    }
    let Some(items) = value.as_array() else {
        return true;
    };
    for (index, item) in items.iter().enumerate() {
        if items[..index]
            .iter()
            .any(|previous| kiana_json::js_object::deep_equal(previous, item))
        {
            return false;
        }
    }
    true
}

/// `CheckContains`：`minContains: 0` 只让“至少一个”检查失效，`maxContains` 仍单独生效。
pub(super) fn check_contains(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    if !is_contains(schema) {
        return true;
    }
    if get(schema, "minContains").and_then(Value::as_f64) == Some(0.0) {
        return true;
    }
    let Some(items) = value.as_array() else {
        return true;
    };
    if items.is_empty() {
        return false;
    }
    let Some(contains) = get(schema, "contains") else {
        return true;
    };
    let mut matched = false;
    for (index, item) in items.iter().enumerate() {
        if check_schema(contains, item, frame, context) {
            context.add_index(index);
            matched = true;
        }
    }
    matched
}

/// `CheckMaxContains`（不记录已求值下标）。
pub(super) fn check_max_contains(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    if !is_contains(schema) {
        return true;
    }
    let Some(max) = get(schema, "maxContains").and_then(Value::as_f64) else {
        return true;
    };
    let Some(items) = value.as_array() else {
        return true;
    };
    let Some(contains) = get(schema, "contains") else {
        return true;
    };
    let mut count = 0usize;
    for item in items {
        if check_schema(contains, item, frame, context) {
            count += 1;
        }
    }
    count as f64 <= max
}

/// `CheckMinContains`（匹配的下标全部记录为已求值）。
pub(super) fn check_min_contains(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    if !is_contains(schema) {
        return true;
    }
    let Some(min) = get(schema, "minContains").and_then(Value::as_f64) else {
        return true;
    };
    let Some(items) = value.as_array() else {
        return true;
    };
    let Some(contains) = get(schema, "contains") else {
        return true;
    };
    let mut count = 0usize;
    for (index, item) in items.iter().enumerate() {
        if check_schema(contains, item, frame, context) {
            context.add_index(index);
            count += 1;
        }
    }
    count as f64 >= min
}

/// `CheckUnevaluatedItems`：`prefixItems`/`items`/`contains` 等关键字把下标记为已求值。
pub(super) fn check_unevaluated_items(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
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
    for (index, item) in items.iter().enumerate() {
        if context.indices().contains(&index) {
            continue;
        }
        if !check_schema(unevaluated, item, frame, context) {
            return false;
        }
        context.add_index(index);
    }
    true
}
