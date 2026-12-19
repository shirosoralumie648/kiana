//! JavaScript-compatible string, time, and key operations for session persistence.

use kiana_ai::types::{JsonObject, JsonValue};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

// ---------------------------------------------------------------------------
// 通用 JS 助手
// ---------------------------------------------------------------------------

/// ECMAScript `String.prototype.trim()`（`WhiteSpace` + `LineTerminator`）。
pub(crate) fn js_trim(text: &str) -> &str {
    fn is_js_whitespace(c: char) -> bool {
        matches!(
            c,
            '\u{0009}'..='\u{000D}'
                | '\u{0020}'
                | '\u{00A0}'
                | '\u{1680}'
                | '\u{2000}'..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
        )
    }
    text.trim_matches(is_js_whitespace)
}

/// `Date.now()`。
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn now_epoch_millis() -> i64 {
    kiana_ai::model_catalog::now_epoch_millis()
}

/// JS 真值语义（`if (value)`）：`null`/`false`/`0`/`""` 为假，其余（含空数组/空对象）为真。
pub(crate) fn js_truthy(value: &JsonValue) -> bool {
    match value {
        JsonValue::Null => false,
        JsonValue::Bool(value) => *value,
        JsonValue::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        JsonValue::String(text) => !text.is_empty(),
        JsonValue::Array(_) | JsonValue::Object(_) => true,
    }
}

/// JS `Map` 键的 SameValueZero 比较（用于 `id` 不是字符串时的原始键）。
///
/// - 数字按 f64 比较（`JSON.parse` 与 JS 一样把数字读成 f64；`-0 === +0`）；
/// - `null` / 布尔 / 字符串按值比较；
/// - 对象与数组按引用比较：每次 `JSON.parse` 都产生新引用，因此内容相同也不相等。
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn js_map_key_eq(left: &JsonValue, right: &JsonValue) -> bool {
    match (left, right) {
        (JsonValue::Null, JsonValue::Null) => true,
        (JsonValue::Bool(left), JsonValue::Bool(right)) => left == right,
        (JsonValue::Number(left), JsonValue::Number(right)) => {
            match (left.as_f64(), right.as_f64()) {
                (Some(left), Some(right)) => left == right,
                _ => false,
            }
        }
        (JsonValue::String(left), JsonValue::String(right)) => left == right,
        _ => false,
    }
}

/// JS 模板字符串 / `String(value)` 语义；`undefined` 用 `None` 表示。
pub(crate) fn js_to_string(value: Option<&JsonValue>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(JsonValue::Null) => "null".to_string(),
        Some(JsonValue::Bool(value)) => value.to_string(),
        Some(JsonValue::Number(number)) => {
            kiana_ai::utils::error_body::safe_json_stringify(&JsonValue::Number(number.clone()))
        }
        Some(JsonValue::String(text)) => text.clone(),
        Some(JsonValue::Array(items)) => items
            .iter()
            .map(|item| match item {
                // `Array.prototype.toString`：null/undefined 元素写成空串。
                JsonValue::Null => String::new(),
                other => js_to_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(JsonValue::Object(_)) => "[object Object]".to_string(),
    }
}

/// `new Date().toISOString()`。
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn now_iso_string() -> String {
    kiana_ai::model_catalog::js_date_to_iso_string(now_epoch_millis())
}

/// V8 `kMaxTimeInMs`（±8.64e15）；`TimeClip` 之外的日期为 Invalid Date。
const MAX_TIME_IN_MS: f64 = 864_000_000.0 * 10_000_000.0;

/// JS `TimeClip(value)`：非有限或超出 ±8.64e15 → `NaN`，否则截断为整数毫秒。
fn time_clip(value: f64) -> f64 {
    if !value.is_finite() || value.abs() > MAX_TIME_IN_MS {
        f64::NAN
    } else {
        value.trunc()
    }
}

/// `new Date(value).getTime()`：按 `Date` 构造器的强制转换规则处理任意 JSON 值。
///
/// - 缺省（`undefined`）→ `NaN`；`null` → 0；
/// - 布尔 → 0/1；数字 → 毫秒（TimeClip）；
/// - 字符串 → `Date.parse`；
/// - 数组 → `Array.prototype.toString` 后再 `Date.parse`；对象 → `"[object Object]"`（`NaN`）。
pub(crate) fn js_date_constructor_time(value: Option<&JsonValue>) -> f64 {
    match value {
        None => f64::NAN,
        Some(JsonValue::Null) => 0.0,
        Some(JsonValue::Bool(value)) => {
            if *value {
                1.0
            } else {
                0.0
            }
        }
        Some(JsonValue::Number(number)) => time_clip(number.as_f64().unwrap_or(f64::NAN)),
        Some(JsonValue::String(text)) => kiana_ai::model_catalog::js_date_parse(text)
            .map(time_clip)
            .unwrap_or(f64::NAN),
        Some(JsonValue::Array(items)) => {
            let text = items
                .iter()
                .map(|item| match item {
                    // `Array.prototype.join`：null/undefined 元素写成空串。
                    JsonValue::Null => String::new(),
                    other => js_to_string(Some(other)),
                })
                .collect::<Vec<_>>()
                .join(",");
            kiana_ai::model_catalog::js_date_parse(&text)
                .map(time_clip)
                .unwrap_or(f64::NAN)
        }
        Some(JsonValue::Object(_)) => f64::NAN,
    }
}

/// `JSON.stringify(value)`（JS 键序与数字格式）。
pub(crate) fn json_stringify_js<T: Serialize>(value: &T) -> String {
    let value = serde_json::to_value(value).unwrap_or(JsonValue::Null);
    kiana_ai::utils::error_body::safe_json_stringify(&value)
}

/// [`JsonValue`] → [`JsonObject`]（非对象时为 `None`）。
pub(crate) fn json_object_from_value(value: JsonValue) -> Option<JsonObject> {
    match value {
        JsonValue::Object(map) => Some(kiana_ai::utils::json_parse::json_object_from_map(map)),
        _ => None,
    }
}

/// `IndexMap` → `serde_json::Map`（保持插入序）。
pub(crate) fn to_serde_map(object: &JsonObject) -> serde_json::Map<String, JsonValue> {
    let mut map = serde_json::Map::with_capacity(object.len());
    for (key, value) in object {
        map.insert(key.clone(), value.clone());
    }
    map
}

/// JS `Number(value)`：JSON 值 → `f64`（不可转换时为 `NaN`）。
///
/// 用于迁移里的 `version` 比较（TS 的 `header?.version ?? 1` 后直接做 `<`/`>=`）。
fn js_number_value(value: &JsonValue) -> f64 {
    match value {
        JsonValue::Null => 0.0,
        JsonValue::Bool(value) => {
            if *value {
                1.0
            } else {
                0.0
            }
        }
        JsonValue::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        JsonValue::String(text) => js_parse_number_string(text),
        JsonValue::Array(items) => js_parse_number_string(&js_array_to_string(items)),
        JsonValue::Object(_) => f64::NAN,
    }
}

/// `header?.version ?? 1`：`null`/缺省为 `None`（调用方回退到 1），其余按 JS `Number()`。
pub(super) fn js_version_number(value: Option<&JsonValue>) -> Option<f64> {
    match value {
        None | Some(JsonValue::Null) => None,
        Some(value) => Some(js_number_value(value)),
    }
}

/// JS `Number(string)`（`StringNumericLiteral`）：空串/空白 → 0，`Infinity`、`0x`/`0b`/`0o`
/// 前缀与十进制支持，其余 → `NaN`。Rust 的 `f64::from_str` 接受 `inf`/`NaN` 等 JS 不接受的
/// 拼写，因此先按 JS 语法校验。
fn js_parse_number_string(text: &str) -> f64 {
    let text = js_trim(text);
    if text.is_empty() {
        return 0.0;
    }
    let (sign, body) = match text.as_bytes()[0] {
        b'+' => (1.0, &text[1..]),
        b'-' => (-1.0, &text[1..]),
        _ => (1.0, text),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    // 进制前缀不允许带符号（`Number("-0x10")` 是 NaN）。
    if !text.starts_with('+') && !text.starts_with('-') {
        if let Some(digits) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
            return parse_radix_digits(digits, 16);
        }
        if let Some(digits) = body.strip_prefix("0b").or_else(|| body.strip_prefix("0B")) {
            return parse_radix_digits(digits, 2);
        }
        if let Some(digits) = body.strip_prefix("0o").or_else(|| body.strip_prefix("0O")) {
            return parse_radix_digits(digits, 8);
        }
    }
    if !is_decimal_number_literal(body) {
        return f64::NAN;
    }
    match body.parse::<f64>() {
        Ok(value) => sign * value,
        Err(_) => f64::NAN,
    }
}

/// `0x`/`0b`/`0o` 之后的数字串（至少一位，全部合法）。
fn parse_radix_digits(digits: &str, radix: u32) -> f64 {
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return f64::NAN;
    }
    match u128::from_str_radix(digits, radix) {
        Ok(value) => value as f64,
        // 超出 u128 时按 JS 的浮点舍入值：逐位累加。
        Err(_) => digits.chars().fold(0.0_f64, |acc, c| {
            let digit = c.to_digit(radix).unwrap_or(0) as f64;
            acc * radix as f64 + digit
        }),
    }
}

/// JS `StrDecimalLiteral`（不含 `Infinity`）：`digits[.digits][e[+-]digits]` 或
/// `.digits[e...]`，整体必须消费完。
fn is_decimal_number_literal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut digits = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
        digits += 1;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
            index += 1;
        }
        let mut exponent_digits = 0;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            exponent_digits += 1;
        }
        if exponent_digits == 0 {
            return false;
        }
    }
    index == bytes.len()
}

/// `Array.prototype.toString()`：元素以 `,` 连接，`null`/`undefined` 元素为空串。
fn js_array_to_string(items: &[JsonValue]) -> String {
    items
        .iter()
        .map(|item| match item {
            JsonValue::Null => String::new(),
            other => js_to_string(Some(other)),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// 任意 JSON 值 → `String` 的宽松反序列化（按 JS `String(value)`；缺省由 `default` 提供空串）。
///
/// TS 的 `thinking_level_change.thinkingLevel` / `model_change.provider` / `modelId` 只做属性
/// 读取，不做类型校验：数字/布尔等原始值会被下游直接使用。Rust 的字段是 `String`，用 JS
/// `String(value)` 承载（例如 `5` → `"5"`）。
pub(super) fn deserialize_lenient_js_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = JsonValue::deserialize(deserializer)?;
    Ok(js_to_string(Some(&value)))
}

/// 任意 JSON 值 → `f64` 的宽松反序列化（按 JS `Number(value)`；缺省由 `default` 提供 `0`）。
///
/// TS 不校验 `compaction.tokensBefore`：数字字符串/数组等原始值参与后续算术。
pub(super) fn deserialize_lenient_js_number<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = JsonValue::deserialize(deserializer)?;
    Ok(js_number_value(&value))
}

/// `Option<T>` 的宽松反序列化：字段存在且能解析为 `T` 时保留，否则按 `undefined`。
///
/// TS 的 `compaction.usage` / `systemMessage` 等字段只做属性读取或真值判断，类型错误不会
/// 让整个条目失效（`getLatestCompactionEntry` 只看 `type`）。
pub(super) fn deserialize_lenient_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Option::<JsonValue>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value::<T>(value).ok()))
}

/// `Option<f64>` 的宽松反序列化：**只有** JSON 数字保留（TS 的 `typeof value === "number"`），
/// 其余类型按 `undefined`（`string` 数字不参与 v1 迁移）。
pub(super) fn deserialize_lenient_number_option<'de, D>(
    deserializer: D,
) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<JsonValue>::deserialize(deserializer)?;
    Ok(match value {
        Some(JsonValue::Number(number)) => number.as_f64(),
        _ => None,
    })
}

/// `Option<bool>` 的宽松反序列化：非布尔值按 `undefined`。
pub(super) fn deserialize_lenient_bool_option<'de, D>(
    deserializer: D,
) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<JsonValue>::deserialize(deserializer)?;
    Ok(match value {
        Some(JsonValue::Bool(value)) => Some(value),
        _ => None,
    })
}

/// 保留“键存在且为 JSON `null`”与“键缺省”的区别。
pub(super) fn deserialize_present_json<'de, D>(
    deserializer: D,
) -> Result<Option<JsonValue>, D::Error>
where
    D: Deserializer<'de>,
{
    JsonValue::deserialize(deserializer).map(Some)
}

/// `version?: number` 的宽松反序列化（v1 无该键）。
///
/// TS 的 `header?.version ?? 1` 保留任意原始值，随后用 JS 关系比较（`Number` 强制转换）：
/// 数字字符串按数值参与比较，无法转换的值（`"abc"`、数组、对象）得到 `NaN`，所有比较均为
/// false（不触发任何字段迁移）。
pub(super) fn deserialize_lenient_version<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<JsonValue>::deserialize(deserializer)?;
    Ok(js_version_number(value.as_ref()))
}

/// `string | undefined` 字段的宽松反序列化：非字符串按 `undefined` 处理。
///
/// TS 的 header 只校验 `type` 与 `id`；`cwd`/`timestamp`/`parentSession` 即使类型错误，
/// header 仍然有效（读取方按 `typeof === "string"` 判断）。
pub(super) fn deserialize_lenient_option_string<'de, D>(
    deserializer: D,
) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<JsonValue>::deserialize(deserializer)?;
    Ok(match value {
        Some(JsonValue::String(text)) => Some(text),
        _ => None,
    })
}
