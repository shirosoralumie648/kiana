//! JavaScript-compatible argument coercion and validation for legacy RPC commands.

use serde_json::Value;

use crate::legacy_output::{NullishReceiver, property_access_error};

/// `command.<key>`（非对象命令没有字段）。
pub(super) fn command_field<'a>(command: &'a Value, key: &str) -> Option<&'a Value> {
    command.as_object().and_then(|map| map.get(key))
}

/// JS 模板字符串里的 `String(value)`（`undefined` 用 `None`）。
pub(super) fn js_string(value: Option<&Value>) -> String {
    kiana_json::js_string::js_string(value)
}

/// `String(number)` 的 JS 文本（`format_js_number` 把非有限值写成 `null`）。
pub(super) fn js_number_string(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value == f64::INFINITY {
        "Infinity".to_string()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".to_string()
    } else {
        kiana_json::js_num::format_js_number(value)
    }
}

/// JS 真值判断（`undefined`/`null` 为假）。
pub(super) fn is_truthy(value: Option<&Value>) -> bool {
    kiana_json::js_string::is_truthy(value)
}

/// V8 在非字符串上调用方法时抛出的 TypeError 文本（`text.startsWith` /
/// `command.name.trim`）。JSON 字符串是原始值，方法调用正常；其余值没有该方法。
pub(super) fn text_field_type_error(value: Option<&Value>, receiver: &str, method: &str) -> String {
    match value {
        None => property_access_error(NullishReceiver::Undefined, method),
        Some(Value::Null) => property_access_error(NullishReceiver::Null, method),
        Some(_) => format!("{receiver}.{method} is not a function"),
    }
}

/// 取字符串字段；缺失/`null` 按 TS 的字段访问抛 TypeError，其它非字符串值按 TS 的
/// 方法调用抛 `{receiver}.{method} is not a function`（**不**做 `String(value)` 强转）。
pub(super) fn required_text_field(
    command: &Value,
    key: &str,
    receiver: &str,
    method: &str,
) -> Result<String, String> {
    match command_field(command, key) {
        Some(Value::String(text)) => Ok(text.clone()),
        other => Err(text_field_type_error(other, receiver, method)),
    }
}

/// 真值字段的 `String(value)`：falsy（缺失、`null`、`false`、`0`、`""`）返回 `None`，
/// 其余按 JS `String(v)` 强转（TS 里这些值会经模板字符串进入提示词）。
pub(super) fn truthy_js_string(value: Option<&Value>) -> Option<String> {
    value
        .filter(|value| is_truthy(Some(value)))
        .map(|value| js_string(Some(value)))
}

/// 供测试断言错误文本时使用（与 TS `String(value)` 一致）。
#[doc(hidden)]
pub fn js_value_string(value: Option<&Value>) -> String {
    js_string(value)
}
