//! TypeBox `ErrorSchema` 的错误收集入口和递归调度。

use serde_json::Value;

use super::ValidationError;
use super::check::{check_type, is_multiple_of};
use super::context::Context;
use super::error_applicators::{
    error_all_of, error_any_of, error_if, error_not, error_one_of, error_ref,
};
use super::error_arrays::{
    error_additional_items, error_contains, error_item_limit, error_items, error_max_contains,
    error_min_contains, error_prefix_items, error_unevaluated_items, error_unique_items,
};
use super::error_objects::{
    error_additional_properties, error_dependencies, error_pattern_properties, error_properties,
    error_property_count, error_property_names, error_required, error_unevaluated_properties,
};
use super::formats::format_test;
use super::graphemes::{is_max_length, is_min_length};
use super::patterns::{compile_pattern, regex_test};
use super::references::RefFrame;
use super::schema::get;

/// `Errors(schema, value)`：与 `Compile(schema).Errors(value)` 同序、同文本、同 `params`。
///
/// 返回顺序是关键字遍历顺序（不是按 `instance_path` 排序），最多 [`MAX_ERRORS`](super::MAX_ERRORS) 条；达到
/// 上限后更深层的子 schema 不再展开。列表为空**不保证**校验通过：`$ref` 指向非 schema 的
/// 分支会返回失败却不产生错误，[`validate_tool_arguments`](super::validate_tool_arguments) 因此准备了
/// `Unknown validation error` 兜底。
pub fn collect_json_schema_errors(schema: &Value, value: &Value) -> Vec<ValidationError> {
    collect_json_schema_errors_with_root(schema, schema, value)
}

/// 校验 `value` 是否符合 `schema`，但用 `root` 解析相对 `$ref`。
///
/// 子 schema 可能引用只定义在输出契约根上的 `$defs`（例如产物的属性 schema 是
/// `{"$ref":"#/$defs/Finding"}`）；直接把它当作校验根会让合法提交被拒绝。
pub fn collect_json_schema_errors_with_root(
    root: &Value,
    schema: &Value,
    value: &Value,
) -> Vec<ValidationError> {
    let frame = RefFrame { root, refs: &[] };
    let mut context = Context::new();
    error_schema(schema, "", value, &mut context, &frame);
    context.errors
}

/// `ErrorType`。
fn error_type(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    if check_type(schema, value) {
        return true;
    }
    let schema_type = get(schema, "type").cloned().unwrap_or(Value::Null);
    context.add_error(ValidationError::new(
        "type",
        instance_path.to_string(),
        serde_json::json!({ "type": schema_type }),
    ));
    let _ = frame;
    false
}

/// `ErrorMaxLength` / `ErrorMinLength` / `ErrorFormat` / `ErrorPattern`（字符串关键字，
/// 顺序与 typebox 一致：maxLength → minLength → format → pattern）。
fn error_string_keywords(
    schema: &Value,
    instance_path: &str,
    text: &str,
    context: &mut Context,
) -> bool {
    let mut result = true;
    for (keyword, is_min) in [("maxLength", false), ("minLength", true)] {
        let Some(Value::Number(limit)) = get(schema, keyword) else {
            continue;
        };
        let Some(limit_value) = limit.as_f64() else {
            continue;
        };
        // 与 `check_string_length` 相同：`f64 as usize` 会截断/饱和，正常 schema 的非负
        // 整数 limit 不受影响。
        let ok = if is_min {
            is_min_length(text, limit_value as usize)
        } else {
            is_max_length(text, limit_value as usize)
        };
        if !ok {
            context.add_error(ValidationError::new(
                keyword,
                instance_path.to_string(),
                serde_json::json!({ "limit": limit.clone() }),
            ));
            result = false;
        }
    }
    if let Some(Value::String(name)) = get(schema, "format")
        && !format_test(name, text)
    {
        context.add_error(ValidationError::new(
            "format",
            instance_path.to_string(),
            serde_json::json!({ "format": name }),
        ));
        result = false;
    }
    if let Some(Value::String(pattern)) = get(schema, "pattern")
        && !regex_test(compile_pattern(pattern).as_ref(), text)
    {
        context.add_error(ValidationError::new(
            "pattern",
            instance_path.to_string(),
            serde_json::json!({ "pattern": pattern }),
        ));
        result = false;
    }
    result
}

/// 数值比较函数（`<`/`>`/`<=`/`>=`）。
type ComparisonFn = fn(f64, f64) -> bool;

/// 数值关键字的错误收集（`exclusiveMaximum` → `exclusiveMinimum` → `maximum` → `minimum`
/// → `multipleOf`，与 typebox 的顺序一致）。
fn error_number_keywords(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
) -> bool {
    let mut result = true;
    let comparisons: [(&str, &str, ComparisonFn); 4] = [
        ("exclusiveMaximum", "<", |a, b| a < b),
        ("exclusiveMinimum", ">", |a, b| a > b),
        ("maximum", "<=", |a, b| a <= b),
        ("minimum", ">=", |a, b| a >= b),
    ];
    for (keyword, comparison, compare) in comparisons {
        let Some(Value::Number(limit)) = get(schema, keyword) else {
            continue;
        };
        let (Some(limit_value), Some(number)) = (limit.as_f64(), value.as_f64()) else {
            continue;
        };
        if !compare(number, limit_value) {
            context.add_error(ValidationError::new(
                keyword,
                instance_path.to_string(),
                serde_json::json!({ "comparison": comparison, "limit": limit.clone() }),
            ));
            result = false;
        }
    }
    if let Some(Value::Number(divisor)) = get(schema, "multipleOf")
        && let (Some(divisor_value), Some(number)) = (divisor.as_f64(), value.as_f64())
        && !is_multiple_of(number, divisor_value)
    {
        context.add_error(ValidationError::new(
            "multipleOf",
            instance_path.to_string(),
            serde_json::json!({ "multipleOf": divisor }),
        ));
        result = false;
    }
    result
}

/// `ErrorConst`。
fn error_const(schema: &Value, instance_path: &str, value: &Value, context: &mut Context) -> bool {
    let Some(constant) = schema.as_object().and_then(|map| map.get("const")) else {
        return true;
    };
    if kiana_json::js_object::deep_equal(value, constant) {
        return true;
    }
    context.add_error(ValidationError::new(
        "const",
        instance_path.to_string(),
        serde_json::json!({ "allowedValue": constant }),
    ));
    false
}

/// `ErrorEnum`。
fn error_enum(schema: &Value, instance_path: &str, value: &Value, context: &mut Context) -> bool {
    let Some(Value::Array(options)) = get(schema, "enum") else {
        return true;
    };
    if options
        .iter()
        .any(|option| kiana_json::js_object::deep_equal(value, option))
    {
        return true;
    }
    context.add_error(ValidationError::new(
        "enum",
        instance_path.to_string(),
        serde_json::json!({ "allowedValues": options }),
    ));
    false
}

/// `ErrorSchemaBoolean` / 非 schema：`schema is false`。
///
/// 与 `check_schema` 不同，这里**不短路**：每个关键字组都会执行。`result = error_xxx(...)
/// && result` 把调用放在 `&&` 左边，正是为了让副作用（追加错误）一定发生，`result` 只记录
/// 整体结论。因此错误列表按固定的关键字顺序排列，而不是“第一个失败点”。递归入口先检查
/// 容量（[`MAX_ERRORS`](super::MAX_ERRORS)），满了立即返回 false，不再为无法展示的错误继续遍历。
pub(super) fn error_schema(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    if context.at_capacity() {
        return false;
    }
    match schema {
        Value::Bool(true) => return true,
        Value::Bool(false) => {
            context.add_error(ValidationError::new(
                "boolean",
                instance_path.to_string(),
                serde_json::json!({}),
            ));
            return false;
        }
        Value::Object(_) => {}
        _ => {
            context.add_error(ValidationError::new(
                "boolean",
                instance_path.to_string(),
                serde_json::json!({}),
            ));
            return false;
        }
    }
    let mut result = error_type(schema, instance_path, value, context, frame);
    if value.is_object() {
        result = error_required(schema, instance_path, value, context) && result;
        result =
            error_additional_properties(schema, instance_path, value, context, frame) && result;
        result = error_dependencies(schema, instance_path, value, context, frame) && result;
        result = error_pattern_properties(schema, instance_path, value, context, frame) && result;
        result = error_properties(schema, instance_path, value, context, frame) && result;
        result = error_property_names(schema, instance_path, value, context, frame) && result;
        result = error_property_count(schema, instance_path, value, context, "minProperties", true)
            && result;
        result = error_property_count(
            schema,
            instance_path,
            value,
            context,
            "maxProperties",
            false,
        ) && result;
    }
    if value.is_array() {
        // 与 typebox 的 `ErrorSchema` 同序：additionalItems、contains、items、maxContains、
        // maxItems、minContains、minItems、prefixItems、uniqueItems。
        result = error_additional_items(schema, instance_path, value, context, frame) && result;
        result = error_contains(schema, instance_path, value, context, frame) && result;
        result = error_items(schema, instance_path, value, context, frame) && result;
        result = error_max_contains(schema, instance_path, value, context, frame) && result;
        result =
            error_item_limit(schema, instance_path, value, context, "maxItems", false) && result;
        result = error_min_contains(schema, instance_path, value, context, frame) && result;
        result =
            error_item_limit(schema, instance_path, value, context, "minItems", true) && result;
        result = error_prefix_items(schema, instance_path, value, context, frame) && result;
        result = error_unique_items(schema, instance_path, value, context) && result;
    }
    if let Value::String(text) = value {
        result = error_string_keywords(schema, instance_path, text, context) && result;
    }
    if value.is_number() {
        result = error_number_keywords(schema, instance_path, value, context) && result;
    }
    result = error_ref(schema, instance_path, value, context, frame) && result;
    result = error_const(schema, instance_path, value, context) && result;
    result = error_enum(schema, instance_path, value, context) && result;
    result = error_if(schema, instance_path, value, context, frame) && result;
    result = error_not(schema, instance_path, value, context, frame) && result;
    result = error_all_of(schema, instance_path, value, context, frame) && result;
    result = error_any_of(schema, instance_path, value, context, frame) && result;
    result = error_one_of(schema, instance_path, value, context, frame) && result;
    result = error_unevaluated_items(schema, instance_path, value, context, frame) && result;
    // `unevaluatedProperties` 的门控是 `G.IsObject(value)`（数组也算 object，用下标作键）。
    if value.is_object() || value.is_array() {
        result =
            error_unevaluated_properties(schema, instance_path, value, context, frame) && result;
    }
    result
}
