//! JS 数字的 serde 桥与 JSON 对象类型别名。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 以 ECMAScript `Number::toString` 的文本写一个 `f64`。
///
/// 先由 `kiana_json::js_num::format_js_number` 生成文本，再用
/// `serde_json::value::RawValue` 原样写进输出：若直接调用 `serialize_f64`，数字会经过
/// serde_json 自己的格式化路径，得不到 JS 的文本形式（例如 `-0` 与极大指数的写法）。
/// 非有限值按 `JSON.stringify` 的规则写成 `null`。
pub fn serialize_js_number<S: serde::Serializer>(
    value: &f64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::Error;
    let text = if value.is_finite() {
        kiana_json::js_num::format_js_number(*value)
    } else {
        // `JSON.stringify` 把 NaN/±Infinity 写成 null。
        "null".to_owned()
    };
    let raw = serde_json::value::RawValue::from_string(text).map_err(S::Error::custom)?;
    raw.serialize(serializer)
}

/// `Option<f64>` 版本（`None` → `null`；调用方通常配 `skip_serializing_if`）。
pub fn serialize_js_number_opt<S: serde::Serializer>(
    value: &Option<f64>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(number) => serialize_js_number(number, serializer),
        None => serializer.serialize_none(),
    }
}

/// `f64` 反序列化（JSON 数字 → f64；`null` 报错）。
pub fn deserialize_f64<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(number) => number
            .as_f64()
            .ok_or_else(|| serde::de::Error::custom("expected a number")),
        _ => Err(serde::de::Error::custom("expected a number")),
    }
}

/// `Option<f64>` 版本。
pub fn deserialize_f64_opt<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f64>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Null => Ok(None),
        Value::Number(number) => number
            .as_f64()
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("expected a number")),
        _ => Err(serde::de::Error::custom("expected a number")),
    }
}

/// `Record<string, unknown>` 的便捷类型（保留插入序）。
///
/// 插入序依赖工作区为 `serde_json` 打开的 `preserve_order` 特性（根 `Cargo.toml`）；该特性
/// 若被移除，`Map` 的遍历顺序会改变，本 crate 里依赖插入序的 `extra` 往返也会随之变化。
/// 需要 JS 的键序（整数样式键在前）时用 `kiana_json::js_object` 的辅助函数。
pub type JsonObject = Map<String, Value>;

/// 与 [`JsonObject`] 相同的 `BTreeMap` 视图（需要稳定排序时用；本 crate 不持久化它）。
pub type SortedJsonObject = BTreeMap<String, Value>;
