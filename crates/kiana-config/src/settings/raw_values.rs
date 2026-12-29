//! 宽松配置解析的原始值回落，以及 getter 使用的 JavaScript 转换规则。

use indexmap::IndexMap;
use kiana_core::http_dispatcher::parse_http_idle_timeout_ms;
use serde_json::Value;

use super::diagnostics::{DiagnosticKind, SettingsDiagnostic};
use super::manager::invalid_setting_error;
use super::manager_types::SettingsValueError;
use super::schema::{PackageSource, Settings, TimeoutSetting};

// Keep the owned deserialization result in the field's frame. Expanding
// this logic for every field reserves all of those temporaries in the same
// unoptimized from_map frame, even when most settings are absent.
pub(super) fn parse_typed_field<T: serde::de::DeserializeOwned>(
    raw: &mut IndexMap<String, Value>,
    extra: &mut IndexMap<String, Value>,
    key: &str,
    field: &mut Option<T>,
) {
    let Some(value) = raw.shift_remove(key) else {
        return;
    };
    if !value.is_null()
        && let Ok(typed) = serde_json::from_value(value.clone())
    {
        *field = Some(typed);
    } else {
        extra.insert(key.to_string(), value);
    }
}

/// `String(number)`（ECMAScript `Number::toString`；`NaN`/`Infinity` 有专门拼写）。
pub(crate) fn js_string_number(value: f64) -> String {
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

/// `String(value)`（JSON 值版）。
pub(super) fn js_string_value(value: &Value) -> String {
    kiana_json::js_string::js_string(Some(value))
}

/// `Math.floor`。
pub(super) fn js_floor(value: f64) -> f64 {
    value.floor()
}

/// `Math.max`：任一参数为 `NaN` 时结果为 `NaN`（Rust 的 `f64::max` 会忽略 `NaN`）。
pub(super) fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `Math.min`：任一参数为 `NaN` 时结果为 `NaN`。
pub(super) fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

// TS 的 getter 直接在 `JSON.parse` 出来的对象上取属性：已知字段的值即使类型不对
// （例如 `compaction.enabled: 0`、`extensions: ["/a", 3]`），getter 仍返回该值，`??`
// 只在 `null`/`undefined` 时回落默认值。Rust 的类型化字段容纳不了这些值，它们的原始
// JSON 保留在 [`Settings::extra`] 里；下面这组 helper 让 getter 在类型化字段缺失时读
// 原始值，并按 JS 语义（`Boolean(value)` / `Number(value)`）解释。

/// `Boolean(value)`。
pub(super) fn js_truthy(value: &Value) -> bool {
    kiana_json::js_string::is_truthy(Some(value))
}

/// `settings[key][nestedKey]` 的原始值：`key` 不是 JSON 对象时视为不存在（可选链）。
pub(super) fn nested_raw(settings: &Settings, key: &str, nested_key: &str) -> Option<Value> {
    nested_raw_at(settings, &[key, nested_key])
}

/// TS 的嵌套 setter 在严格模式下给 `settings[parentKey][propertyKey]` 赋值时，父值不可
/// 赋值所抛出的 `TypeError` 的等价物（`None` 表示可赋值）。
///
/// TS 有两种初始化父对象的写法，决定了哪些原始值会被替换成 `{}`：
/// - `if (!settings[key]) settings[key] = {}`（`nullish_replace = false`）：`null`/缺失
///   以及 **falsy** 原始值（`0`、`""`、`false`）都会被替换成 `{}`，可赋值；
/// - `settings[key] ??= {}`（`nullish_replace = true`）：只有 `null`/缺失会被替换，其它
///   原始值（包括 falsy 的 `0`、`""`、`false`）都会在下一行赋值时抛错。
///
/// 对象和数组是合法的赋值目标（数组的命名属性会被 `JSON.stringify` 忽略）。
///
/// 判定读的是 `settings.raw(parent_key)`：已解析的字段会重新序列化成对象，所以「父对象
/// 已成功解析」时永远可赋值；只有原始值仍是标量且按上述初始化规则不会被替换时才报错。
pub(super) fn nested_parent_assignment_error(
    settings: &Settings,
    parent_key: &str,
    property_key: &str,
    nullish_replace: bool,
) -> Option<SettingsValueError> {
    let raw = settings.raw(parent_key)?;
    match raw {
        Value::Null | Value::Object(_) | Value::Array(_) => None,
        raw => {
            if !nullish_replace && !js_truthy(&raw) {
                return None;
            }
            // V8: `Cannot create property 'showImages' on number '42'`（`typeof` + `String(v)`）。
            Some(SettingsValueError::new(format!(
                "Cannot create property '{property_key}' on {} '{}'",
                kiana_json::js_string::js_typeof(&raw).as_str(),
                js_string_value(&raw)
            )))
        }
    }
}

/// 沿 `path` 逐层取属性（每层都必须是 JSON 对象，对应 TS 的可选链）。
fn nested_raw_at(settings: &Settings, path: &[&str]) -> Option<Value> {
    let (first, rest) = path.split_first()?;
    let mut current = settings.raw(first)?;
    for key in rest {
        match current {
            Value::Object(object) => current = object.get(*key)?.clone(),
            _ => return None,
        }
    }
    Some(current)
}

/// `settings[key] ?? default`：类型化值缺失时用原始值做 JS truthiness。
pub(super) fn boolean_setting(
    settings: &Settings,
    key: &str,
    typed: Option<bool>,
    default: bool,
) -> bool {
    if let Some(value) = typed {
        return value;
    }
    match settings.raw(key) {
        None | Some(Value::Null) => default,
        Some(raw) => js_truthy(&raw),
    }
}

/// `settings[path...][key] ?? default`。
pub(super) fn bounded_setting_integer(
    raw: Option<&Value>,
    path: &str,
    default: u64,
    min: u64,
    max: u64,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> u64 {
    let Some(raw) = raw else {
        return default;
    };
    let (effective, warning) = match raw.as_f64() {
        Some(value) if value.is_finite() => {
            let effective = value.trunc().clamp(min as f64, max as f64) as u64;
            let saturated = max == u64::MAX && value >= max as f64;
            let warning = (value != effective as f64 || saturated)
                .then(|| format!("{path} adjusted to {effective}"));
            (effective, warning)
        }
        _ => (
            default,
            Some(format!("{path} expects a number. Using {default}")),
        ),
    };
    if let Some(message) = warning {
        diagnostics.push(SettingsDiagnostic {
            kind: DiagnosticKind::Warning,
            message,
        });
    }
    effective
}

pub(super) fn nested_boolean_setting(
    settings: &Settings,
    path: &[&str],
    key: &str,
    typed: Option<bool>,
    default: bool,
) -> bool {
    if let Some(value) = typed {
        return value;
    }
    let mut full_path = path.to_vec();
    full_path.push(key);
    match nested_raw_at(settings, &full_path) {
        None | Some(Value::Null) => default,
        Some(raw) => js_truthy(&raw),
    }
}

/// `Number(value)`（ECMAScript `ToNumber`）。
///
/// TS 的 getter 返回原始 JSON 值；Rust 的类型化 getter 只能返回 `f64`，因此按 `ToNumber`
/// 转成消费方做算术时得到的同一个数字（`[1]` → 1、`[]` → 0、`{}` → `NaN`、`"4"` → 4）。
fn js_number_coerce(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        Value::String(text) => kiana_json::parse_js_number(text),
        Value::Bool(flag) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        Value::Null => 0.0,
        // `ToPrimitive(array)` = `join(",")`（null/undefined 元素变成空串）。
        Value::Array(items) => {
            let joined = items
                .iter()
                .map(|item| match item {
                    Value::Null => String::new(),
                    other => js_string_value(other),
                })
                .collect::<Vec<_>>()
                .join(",");
            kiana_json::parse_js_number(&joined)
        }
        // `ToPrimitive(object)` = `"[object Object]"` → NaN。
        Value::Object(_) => f64::NAN,
    }
}

/// `settings[key] ?? default`（数值语境）。
pub(super) fn number_setting(
    settings: &Settings,
    key: &str,
    typed: Option<f64>,
    default: f64,
) -> f64 {
    if let Some(value) = typed {
        return value;
    }
    match settings.raw(key) {
        None | Some(Value::Null) => default,
        Some(raw) => js_number_coerce(&raw),
    }
}

/// `settings[path...][key] ?? default`（数值语境）。
pub(super) fn nested_number_setting(
    settings: &Settings,
    path: &[&str],
    key: &str,
    typed: Option<f64>,
    default: f64,
) -> f64 {
    if let Some(value) = typed {
        return value;
    }
    let mut full_path = path.to_vec();
    full_path.push(key);
    match nested_raw_at(settings, &full_path) {
        None | Some(Value::Null) => default,
        Some(raw) => js_number_coerce(&raw),
    }
}

/// `settings[path...][key]`（数值语境，没有默认值）。
pub(super) fn optional_nested_number_setting(
    settings: &Settings,
    path: &[&str],
    key: &str,
    typed: Option<f64>,
) -> Option<f64> {
    if typed.is_some() {
        return typed;
    }
    let mut full_path = path.to_vec();
    full_path.push(key);
    match nested_raw_at(settings, &full_path) {
        None | Some(Value::Null) => None,
        Some(raw) => Some(js_number_coerce(&raw)),
    }
}

/// 字符串数组：类型化字段缺失时按元素逐个解析原始数组（保留合法元素）。
///
/// TS 是 `[...(settings[key] ?? [])]`：数组展开保留原始元素（含非字符串，Rust 的
/// `Vec<String>` 表示不了）；字符串按**码点**展开（与数组展开的字符串迭代器一致）。
pub(super) fn string_array_setting(
    settings: &Settings,
    key: &str,
    typed: &Option<Vec<String>>,
) -> Vec<String> {
    if let Some(values) = typed {
        return values.clone();
    }
    match settings.raw(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        Some(Value::String(text)) => text
            .chars()
            .map(|character| character.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// `string[] | undefined` 的同款回落（`getEnabledModels`）。
///
/// TS 的 `getEnabledModels()` 直接返回原始值（不校验、也不展开）：非数组值（字符串/数字）
/// 会原样返回。Rust 的 `Option<Vec<String>>` 表示不了，非数组一律 `None`（类型级偏差）。
pub(super) fn optional_string_array_setting(
    settings: &Settings,
    key: &str,
    typed: &Option<Vec<String>>,
) -> Option<Vec<String>> {
    if let Some(values) = typed {
        return Some(values.clone());
    }
    match settings.raw(key) {
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
        ),
        _ => None,
    }
}

/// `getNpmCommand()` 的回落：TS 是 `command ? [...command] : undefined`。
///
/// `??` 不适用——这里用的是 **truthiness**：空串 / `0` / `false` / `null` 都得到
/// `undefined`；非空字符串按码点展开（`[...\"npm\"]` → `[\"n\",\"p\",\"m\"]`）。
pub(super) fn npm_command_setting(settings: &Settings) -> Option<Vec<String>> {
    if let Some(values) = &settings.npm_command {
        return Some(values.clone());
    }
    match settings.raw("npmCommand") {
        None | Some(Value::Null) => None,
        Some(raw) if !js_truthy(&raw) => None,
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
        ),
        Some(Value::String(text)) => Some(
            text.chars()
                .map(|character| character.to_string())
                .collect(),
        ),
        // 其它可迭代不了的值在 TS 里抛 `TypeError: ... is not iterable`；Rust 侧无对应初值。
        Some(_) => None,
    }
}

/// `PackageSource[]` 的回落：逐个元素反序列化，非法元素丢弃；字符串按码点展开。
pub(super) fn package_source_array_setting(
    settings: &Settings,
    key: &str,
    typed: &Option<Vec<PackageSource>>,
) -> Vec<PackageSource> {
    if let Some(values) = typed {
        return values.clone();
    }
    match settings.raw(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect(),
        Some(Value::String(text)) => text
            .chars()
            .map(|character| PackageSource::Text(character.to_string()))
            .collect(),
        _ => Vec::new(),
    }
}

/// 字符串设置的真值语义（`if (!settings[key])`）：空串视为缺失。
pub(super) fn truthy_string_setting(
    settings: &Settings,
    key: &str,
    typed: &Option<String>,
) -> Option<String> {
    match typed {
        Some(value) if !value.is_empty() => Some(value.clone()),
        Some(_) => None,
        None => match settings.raw(key) {
            Some(raw) if js_truthy(&raw) => Some(js_string_value(&raw)),
            _ => None,
        },
    }
}

/// `parseTimeoutSetting(value, settingName)`。
///
/// 先看类型化字段：`disabled` 映射成 `0`；`millis` 必须是有限非负数，否则生成逐字错误
/// `Invalid <name> setting: <String(value)>`。类型化字段缺失时读原始 JSON，解释规则复用
/// `http-dispatcher` 的 `parse_http_idle_timeout_ms`（字符串 `"disabled"`/数字等）。
/// 返回 `Ok(None)` 表示完全未设置：HTTP 空闲超时的调用方回落到
/// `DEFAULT_HTTP_IDLE_TIMEOUT_MS`，WebSocket 的调用方直接把它当 `Option` 返回。
///
/// `setting_name` 目前只允许 `"httpIdleTimeoutMs"` 与 `"websocketConnectTimeoutMs"`；
/// 映射用「非前者即后者」，新增设置项时必须同步修改这里。
pub(super) fn timeout_setting(
    settings: &Settings,
    setting_name: &str,
) -> Result<Option<f64>, SettingsValueError> {
    let typed = match setting_name {
        "httpIdleTimeoutMs" => settings.http_idle_timeout_ms,
        _ => settings.websocket_connect_timeout_ms,
    };
    if let Some(typed) = typed {
        match typed {
            TimeoutSetting::Disabled => return Ok(Some(0.0)),
            TimeoutSetting::Millis(value) => {
                if value.is_finite() && value >= 0.0 {
                    return Ok(Some(js_floor(value)));
                }
                return Err(invalid_setting_error(
                    setting_name,
                    &js_string_number(value),
                ));
            }
        }
    }
    match settings.raw(setting_name) {
        Some(raw) => match parse_http_idle_timeout_ms(&raw) {
            Some(timeout_ms) => Ok(Some(timeout_ms)),
            None => Err(invalid_setting_error(setting_name, &js_string_value(&raw))),
        },
        None => Ok(None),
    }
}
