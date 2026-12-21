//! Native authorization helpers and account payload utilities.
use super::Value;

/// Only a loopback interface may receive authorization codes.
pub(crate) fn oauth_callback_host() -> String {
    match crate::utils::provider_env::get_provider_env_value("KIANA_OAUTH_CALLBACK_HOST", None)
        .as_deref()
    {
        Some("localhost") => "localhost".into(),
        _ => "127.0.0.1".into(),
    }
}

/// `Math.max(0, value)` 的时长转换（毫秒，非有限值按 0 处理）。
pub(crate) fn delay_duration_ms(delay_ms: f64) -> u64 {
    if !delay_ms.is_finite() || delay_ms <= 0.0 {
        0
    } else {
        delay_ms as u64
    }
}

/// 构造一个 `serde_json::Value::Object`（键序即插入序）。
///
/// 键序靠工作区 `serde_json` 的 `preserve_order` feature（根 `Cargo.toml`）；没有它
/// `serde_json::Map` 会退化成按字典序排序的 `BTreeMap`，`JSON.stringify` 的字节级输出就
/// 不再一致。
pub(crate) fn json_object(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = serde_json::Map::with_capacity(pairs.len());
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

/// `JSON.stringify(value)`（错误消息里用）。
pub(crate) fn json_stringify(value: &Value) -> String {
    kiana_json::js_object::stringify(value)
}

/// `JSON.stringify(value)`，其中 `None` 对应 TS `readJson` 的失败结果 `null`
/// （错误消息里显示 `"null"`）。
pub(crate) fn json_stringify_nullable(value: Option<&Value>) -> String {
    value
        .map(json_stringify)
        .unwrap_or_else(|| "null".to_string())
}

/// `value` 中名为 `name` 的属性（非对象 / 数组 → `None`，与 JS 属性访问一致）。
pub(crate) fn object_field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(name),
        _ => None,
    }
}

/// `typeof value === "object" && value !== null`（数组也算对象，与 JS 一致）。
pub(crate) fn is_object_like(value: &Value) -> bool {
    matches!(value, Value::Object(_) | Value::Array(_))
}

/// `typeof value === "number" && Number.isFinite(value)` 的数值视图。
pub(crate) fn finite_number(value: Option<&Value>) -> Option<f64> {
    let number = value?.as_f64()?;
    if number.is_finite() {
        Some(number)
    } else {
        None
    }
}
