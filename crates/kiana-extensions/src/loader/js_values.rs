use kiana_ai::types::JsonValue;
use rquickjs::{Ctx, Exception, Function, Object, Value};

use crate::engine::{EngineResult, JsError, JsErrorKind, take_exception};

use super::handler_state::set_last_js_error_stack;
use super::js_callbacks::JsCallbackError;

/// `serde_json::Value` → JS（走 `JSON.parse`，保留键序与 JS 数字语义）。
pub(super) fn json_value<'js>(ctx: &Ctx<'js>, value: &JsonValue) -> EngineResult<Value<'js>> {
    ctx.json_parse(kiana_json::js_object::stringify(value))
}

/// JS 值 → `serde_json::Value`（`JSON.stringify` 语义；`undefined`/函数 → `null`）。
pub(super) fn value_to_json<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> EngineResult<JsonValue> {
    match ctx.json_stringify(value) {
        Ok(Some(text)) => {
            let text = text.to_string()?;
            Ok(serde_json::from_str(&text).unwrap_or(JsonValue::Null))
        }
        Ok(None) => Ok(JsonValue::Null),
        Err(error) => Err(error),
    }
}

pub(super) fn js_error_from_ctx(ctx: &Ctx<'_>) -> JsCallbackError {
    let error: JsError = take_exception(ctx, JsErrorKind::Host);
    // 原始异常的 stack 单独留存：`JsCallbackError` 承载不了它，但 `ExtensionError.stack`
    // 需要（TS 的 `err instanceof Error ? err.stack : undefined`）。
    set_last_js_error_stack(error.stack.clone());
    JsCallbackError {
        name: error.name,
        message: error.message,
    }
}

// ===========================================================================
// JS 值 → kiana-ext-api 类型（注册期转换）
// ===========================================================================

pub(super) fn get_string<'js>(object: &Object<'js>, key: &str) -> EngineResult<Option<String>> {
    match object.get::<_, Option<Value<'js>>>(key)? {
        Some(value) => match value.as_string() {
            Some(text) => Ok(Some(text.to_string()?)),
            None => Ok(None),
        },
        None => Ok(None),
    }
}

pub(super) fn get_json<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    key: &str,
) -> EngineResult<Option<JsonValue>> {
    match object.get::<_, Option<Value<'js>>>(key)? {
        Some(value) if !value.is_undefined() && !value.is_null() => {
            value_to_json(ctx, value).map(Some)
        }
        _ => Ok(None),
    }
}

pub(super) fn get_function<'js>(
    object: &Object<'js>,
    key: &str,
) -> EngineResult<Option<Function<'js>>> {
    Ok(object
        .get::<_, Option<Value<'js>>>(key)?
        .and_then(|value| value.as_function().cloned()))
}

pub(super) fn parse_json<T: serde::de::DeserializeOwned>(
    ctx: &Ctx<'_>,
    value: JsonValue,
    what: &str,
) -> EngineResult<T> {
    serde_json::from_value(value)
        .map_err(|error| Exception::throw_message(ctx, &format!("invalid {what}: {error}")))
}

/// 字符串键的规范化形式（TS `Map` 里 `registerFlag("5", …)` 的键）。
pub(super) fn string_map_key(name: &str) -> String {
    format!("s:{name}")
}

/// JS `Map` 键的规范化形式：`5` 与 `"5"` 是**不同**的键（SameValueZero），Rust 的
/// `IndexMap<String, _>` 无法表达，因此键带类型前缀。
///
/// 对象键在 TS 里按**引用**比较；这里退化为 `String(value)`（`"[object Object]"`）。
/// 只有 flag 的 `registerFlag`/`getFlag` 使用本键，其它注册（事件名、渲染器 customType）
/// 在运行时只按字符串查找，不会观察到引用键的差异。
pub(super) fn js_map_key(value: &Value<'_>) -> String {
    match value.type_of() {
        rquickjs::Type::String => format!(
            "s:{}",
            value
                .as_string()
                .and_then(|text| text.to_string().ok())
                .unwrap_or_default()
        ),
        rquickjs::Type::Int => format!("n:{}", value.as_int().unwrap_or_default()),
        rquickjs::Type::Float => {
            format!(
                "n:{}",
                kiana_json::format_js_number(value.as_float().unwrap_or(f64::NAN))
            )
        }
        rquickjs::Type::Bool => format!("b:{}", value.as_bool().unwrap_or(false)),
        rquickjs::Type::Null => "null".to_string(),
        rquickjs::Type::Undefined => "undefined".to_string(),
        rquickjs::Type::Symbol => "symbol".to_string(),
        rquickjs::Type::BigInt => format!(
            "bigint:{}",
            js_string_coerce(value).unwrap_or_else(|| "0".to_string())
        ),
        _ => format!("o:{}", js_string_coerce(value).unwrap_or_default()),
    }
}

/// JS `String(value)`（在引擎里调用全局 `String`；失败时返回 `None`）。
pub(super) fn js_string_coerce(value: &Value<'_>) -> Option<String> {
    let ctx = value.ctx().clone();
    let to_string: Function<'_> = ctx.globals().get("String").ok()?;
    to_string.call::<_, String>((value.clone(),)).ok()
}

/// TS 模板字符串插值（`${value}`）：`undefined`/`null` 的文本与 `String()` 相同，
/// 但 `String(null)` 也是 `"null"`，这里显式区分只是为了不依赖引擎调用。
pub(super) fn js_template_value(value: &Value<'_>) -> String {
    if value.is_undefined() {
        "undefined".to_string()
    } else if value.is_null() {
        "null".to_string()
    } else {
        js_string_coerce(value).unwrap_or_default()
    }
}

/// Format the V8 diagnostic expected by extensions using the legacy host API.
pub(super) fn legacy_property_read_error(receiver: &str, property: &str) -> String {
    format!(
        include_str!("../../js/legacy_property_read_error.txt"),
        receiver = receiver,
        property = property,
    )
}

/// JS `typeof` 的名字（flag 默认值校验错误里逐字使用）。
pub(super) fn js_typeof(value: &Value<'_>) -> &'static str {
    match value.type_of() {
        rquickjs::Type::Bool => "boolean",
        rquickjs::Type::Int | rquickjs::Type::Float => "number",
        rquickjs::Type::String => "string",
        rquickjs::Type::Function => "function",
        rquickjs::Type::Undefined => "undefined",
        rquickjs::Type::Null | rquickjs::Type::Array | rquickjs::Type::Object => "object",
        rquickjs::Type::Symbol => "symbol",
        rquickjs::Type::BigInt => "bigint",
        rquickjs::Type::Exception => "object",
        rquickjs::Type::Constructor => "function",
        rquickjs::Type::Promise => "object",
        _ => "object",
    }
}
