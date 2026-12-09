//! TypeBox `CheckSchema` 的布尔校验入口和递归调度。

use serde_json::Value;

use super::check_arrays::{
    check_additional_items, check_contains, check_items, check_items_count, check_max_contains,
    check_min_contains, check_prefix_items, check_unevaluated_items, check_unique_items,
};
use super::check_objects::{
    check_additional_properties, check_dependencies, check_pattern_properties, check_properties,
    check_property_count, check_property_names, check_required, check_unevaluated_properties,
};
use super::context::Context;
use super::formats::format_test;
use super::graphemes::{is_max_length, is_min_length};
use super::patterns::{compile_pattern, regex_test};
use super::references::{RefFrame, resolve_ref, value_address};
use super::schema::get;

/// `Check(schema, value)`：逐关键字与 TypeBox 的 `CheckSchema` 同序。
///
/// 只回答“是否合法”、不收集错误。`schema` 既不是对象也不是布尔（例如 `null`）时返回
/// `false`（`check_schema` 的入口分支决定）。对象/数组/字符串/数字各自的关键字分组按固定
/// 顺序短路，所以前面的组失败后，后面的关键字不会执行。需要错误列表时用
/// [`collect_json_schema_errors`](super::collect_json_schema_errors)（独立遍历，有 [`MAX_ERRORS`](super::MAX_ERRORS) 上限，不可假设两者逐分支一致）。
pub fn check_json_schema(schema: &Value, value: &Value) -> bool {
    let frame = RefFrame {
        root: schema,
        refs: &[],
    };
    let mut context = Context::new();
    check_schema(schema, value, &frame, &mut context)
}

/// `CheckTypeName`。
fn check_type_name(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "boolean" => value.is_boolean(),
        "integer" => value
            .as_f64()
            .is_some_and(kiana_json::js_num::is_js_integer),
        "number" => value.is_number(),
        "null" => value.is_null(),
        "string" => value.is_string(),
        "bigint" | "constructor" | "function" | "symbol" | "undefined" | "void" => {
            // JSON 值里不存在这些类型。
            false
        }
        _ => true,
    }
}

/// `CheckType`。
pub(super) fn check_type(schema: &Value, value: &Value) -> bool {
    match get(schema, "type") {
        None => true,
        Some(Value::String(name)) => check_type_name(name, value),
        Some(Value::Array(names)) => {
            names.iter().all(Value::is_string)
                && names.iter().any(|name| {
                    name.as_str()
                        .is_some_and(|name| check_type_name(name, value))
                })
        }
        Some(_) => true,
    }
}

/// `CheckMaxLength` / `CheckMinLength`。
///
/// `limit` 由 `f64` 强转成 `usize`：负数与 `NaN` 饱和为 0，非整数被截断。正常 schema 的
/// 长度限制是非负整数，不受影响；非法 schema（负数/小数限制）会与“直接按数值比较”的语义
/// 产生偏差，例如 `minLength: 2.5` 对 2 个字素会被这里判为通过。
fn check_string_length(schema: &Value, text: &str) -> bool {
    if let Some(Value::Number(limit)) = get(schema, "maxLength")
        && let Some(limit) = limit.as_f64()
        && !is_max_length(text, limit as usize)
    {
        return false;
    }
    if let Some(Value::Number(limit)) = get(schema, "minLength")
        && let Some(limit) = limit.as_f64()
        && !is_min_length(text, limit as usize)
    {
        return false;
    }
    true
}

/// `CheckFormat`。
fn check_format(schema: &Value, text: &str) -> bool {
    match get(schema, "format") {
        Some(Value::String(name)) => format_test(name, text),
        _ => true,
    }
}

/// `CheckPattern`。
fn check_pattern(schema: &Value, text: &str) -> bool {
    match get(schema, "pattern") {
        Some(Value::String(pattern)) => regex_test(compile_pattern(pattern).as_ref(), text),
        Some(_) => true,
        None => true,
    }
}

/// 数值比较关键字的通用实现。
fn compare_number(
    schema: &Value,
    value: &Value,
    keyword: &str,
    compare: fn(f64, f64) -> bool,
) -> bool {
    let Some(Value::Number(limit)) = get(schema, keyword) else {
        return true;
    };
    let (Some(limit), Some(number)) = (limit.as_f64(), value.as_f64()) else {
        return true;
    };
    compare(number, limit)
}

/// `IsMultipleOf`（typebox 的容差实现）。
///
/// 非有限被除数直接放行（JSON 数字不会出现 NaN/∞，该分支在正常调用中不可达）；除数为 0
/// 时模运算得到 `NaN`，最终判为不通过。整数被除数且 `1 / divisor` 为整数时走捷径，避免
/// `0.1` 这类无法精确表示的除数带来伪失败；其余情况用 `1e-10` 容差比较余数。
pub(super) fn is_multiple_of(dividend: f64, divisor: f64) -> bool {
    if !dividend.is_finite() {
        return true;
    }
    if kiana_json::js_num::is_js_integer(dividend) && (1.0 / divisor) % 1.0 == 0.0 {
        return true;
    }
    let modulus = dividend % divisor;
    let tolerance = 1e-10;
    modulus
        .abs()
        .min((modulus - divisor).abs())
        .min((modulus + divisor).abs())
        < tolerance
}

/// `CheckRef`：`$ref` 解析（`#`、`#/a/b`、`#anchor`）。
fn check_ref(schema: &Value, value: &Value, frame: &RefFrame<'_>, context: &mut Context) -> bool {
    let Some(Value::String(reference)) = get(schema, "$ref") else {
        return true;
    };
    let Some(target) = resolve_ref(frame.root, reference) else {
        // 解析不到目标时 typebox 用 `false` 校验，即永远失败。
        return false;
    };
    if !(target.is_object() || target.is_boolean()) {
        // `Schema.IsSchema(target)` 为假：typebox 视为校验失败且不产生错误。
        return false;
    }
    if frame
        .refs
        .iter()
        .any(|(seen, address)| seen == reference && *address == value_address(value))
    {
        // 真环：typebox 会栈溢出（`RangeError`）。这里按“通过”处理，避免 Rust 侧 abort。
        return true;
    }
    let mut refs = frame.refs.to_vec();
    refs.push((reference.clone(), value_address(value)));
    let nested = RefFrame {
        root: frame.root,
        refs: &refs,
    };
    // `CheckRef` 在**新**的 `CheckContext` 里校验目标，成功后再合并键/索引。
    let mut next = Context::new();
    let result = check_schema(&target, value, &nested, &mut next);
    if result {
        context.merge(&next);
    }
    result
}

/// `CheckConst`：JSON 值之间用深比较（`===` 对对象是按引用）。
fn check_const(schema: &Value, value: &Value) -> bool {
    match schema.as_object().and_then(|map| map.get("const")) {
        Some(constant) => kiana_json::js_object::deep_equal(value, constant),
        None => true,
    }
}

/// `CheckEnum`。
fn check_enum(schema: &Value, value: &Value) -> bool {
    match get(schema, "enum") {
        Some(Value::Array(options)) => options
            .iter()
            .any(|option| kiana_json::js_object::deep_equal(value, option)),
        _ => true,
    }
}

/// `CheckIf`：`if`/`then`/`else` 三个子 schema 共享当前上下文（不做 Push/Pop）。
fn check_if(schema: &Value, value: &Value, frame: &RefFrame<'_>, context: &mut Context) -> bool {
    let Some(if_schema) = get(schema, "if") else {
        return true;
    };
    if !(if_schema.is_object() || if_schema.is_boolean()) {
        return true;
    }
    let branch = if check_schema(if_schema, value, frame, context) {
        get(schema, "then")
    } else {
        get(schema, "else")
    };
    match branch {
        Some(branch) if branch.is_object() || branch.is_boolean() => {
            check_schema(branch, value, frame, context)
        }
        _ => true,
    }
}

/// `CheckNot`：子 schema 在**新**上下文里校验；`not` 通过（即子 schema 失败）时把子上下文
/// 栈顶的键/索引合并进来。
fn check_not(schema: &Value, value: &Value, frame: &RefFrame<'_>, context: &mut Context) -> bool {
    match get(schema, "not") {
        Some(not_schema) if not_schema.is_object() || not_schema.is_boolean() => {
            let mut next = Context::new();
            let failed = !check_schema(not_schema, value, frame, &mut next);
            if failed {
                context.merge(&next);
            }
            failed
        }
        _ => true,
    }
}

/// `CheckAllOf`：每个分支独立上下文，全部通过后合并所有分支的键/索引。
fn check_all_of(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    match get(schema, "allOf") {
        Some(Value::Array(schemas)) if schemas.iter().all(|s| s.is_object() || s.is_boolean()) => {
            let mut results: Vec<Context> = Vec::new();
            for nested in schemas {
                let mut next = Context::new();
                if check_schema(nested, value, frame, &mut next) {
                    results.push(next);
                }
            }
            if results.len() == schemas.len() {
                for result in &results {
                    context.merge(result);
                }
                true
            } else {
                false
            }
        }
        _ => true,
    }
}

/// `CheckAnyOf`：每个分支独立上下文，任一通过则合并所有通过分支的键/索引。
fn check_any_of(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    match get(schema, "anyOf") {
        Some(Value::Array(schemas)) if schemas.iter().all(|s| s.is_object() || s.is_boolean()) => {
            let mut results: Vec<Context> = Vec::new();
            for nested in schemas {
                let mut next = Context::new();
                if check_schema(nested, value, frame, &mut next) {
                    results.push(next);
                }
            }
            if results.is_empty() {
                return false;
            }
            for result in &results {
                context.merge(result);
            }
            true
        }
        _ => true,
    }
}

/// `CheckOneOf`：恰好一个分支通过时合并该分支的键/索引。
fn check_one_of(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    match get(schema, "oneOf") {
        Some(Value::Array(schemas)) if schemas.iter().all(|s| s.is_object() || s.is_boolean()) => {
            let mut results: Vec<Context> = Vec::new();
            for nested in schemas {
                let mut next = Context::new();
                if check_schema(nested, value, frame, &mut next) {
                    results.push(next);
                }
            }
            if results.len() != 1 {
                return false;
            }
            for result in &results {
                context.merge(result);
            }
            true
        }
        _ => true,
    }
}

/// `CheckSchema`：按固定的关键字顺序校验（顺序即契约，见下）。
///
/// 顺序本身就是不可见的契约：先 `type`，再按值的种类分组（对象 → 数组 → 字符串 → 数字），
/// 最后是 `$ref`/`const`/`enum`/`if`/`not`/`allOf`/`anyOf`/`oneOf`/`unevaluatedItems`，
/// `unevaluatedProperties` 放在最后（它读取前面关键字记下的“已求值键”）。每组内用 `||`
/// 短路，前面失败就不再求值后面的关键字——这也是它只返回布尔、不产生诊断的原因。
pub(super) fn check_schema(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    match schema {
        Value::Bool(flag) => return *flag,
        Value::Object(_) => {}
        _ => return false,
    }
    if !check_type(schema, value) {
        return false;
    }
    if value.is_object()
        && (!check_required(schema, value)
            || !check_additional_properties(schema, value, frame, context)
            || !check_dependencies(schema, value, frame, context)
            || !check_pattern_properties(schema, value, frame, context)
            || !check_properties(schema, value, frame, context)
            || !check_property_names(schema, value, frame, context)
            || !check_property_count(schema, value, "minProperties", true)
            || !check_property_count(schema, value, "maxProperties", false))
    {
        return false;
    }
    if value.is_array()
        && (!check_additional_items(schema, value, frame, context)
            || !check_contains(schema, value, frame, context)
            || !check_items(schema, value, frame, context)
            || !check_max_contains(schema, value, frame, context)
            || !check_items_count(schema, value)
            || !check_min_contains(schema, value, frame, context)
            || !check_prefix_items(schema, value, frame, context)
            || !check_unique_items(schema, value))
    {
        return false;
    }
    if let Value::String(text) = value
        && (!check_string_length(schema, text)
            || !check_format(schema, text)
            || !check_pattern(schema, text))
    {
        return false;
    }
    if value.is_number() {
        if !compare_number(schema, value, "exclusiveMaximum", |a, b| a < b)
            || !compare_number(schema, value, "exclusiveMinimum", |a, b| a > b)
            || !compare_number(schema, value, "maximum", |a, b| a <= b)
            || !compare_number(schema, value, "minimum", |a, b| a >= b)
        {
            return false;
        }
        if let Some(Value::Number(divisor)) = get(schema, "multipleOf")
            && let (Some(divisor), Some(number)) = (divisor.as_f64(), value.as_f64())
            && !is_multiple_of(number, divisor)
        {
            return false;
        }
    }
    if !check_ref(schema, value, frame, context)
        || !check_const(schema, value)
        || !check_enum(schema, value)
        || !check_if(schema, value, frame, context)
        || !check_not(schema, value, frame, context)
        || !check_all_of(schema, value, frame, context)
        || !check_any_of(schema, value, frame, context)
        || !check_one_of(schema, value, frame, context)
        || !check_unevaluated_items(schema, value, frame, context)
    {
        return false;
    }
    // `unevaluatedProperties` 的门控是 `G.IsObject(value)`（数组也算 object）。
    if (value.is_object() || value.is_array())
        && !check_unevaluated_properties(schema, value, frame, context)
    {
        return false;
    }
    true
}
