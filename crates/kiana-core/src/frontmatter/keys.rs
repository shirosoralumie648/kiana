use serde_json::{Map, Value};

use super::error::Position;
use super::scalar::{FLOAT_RE, INFINITY_RE, INT_DECIMAL_RE, NAN_RE, resolve_plain_scalar};

/// YAML 映射键的身份：对应 yaml 包 `a.value === b.value` 的标量相等语义。
#[derive(Clone, Debug)]
pub(super) enum KeyId {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    /// 集合键：yaml 包按节点身份比较，两个不同节点永不相等。
    Collection,
}

impl PartialEq for KeyId {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (KeyId::Null, KeyId::Null) => true,
            (KeyId::Bool(left), KeyId::Bool(right)) => left == right,
            // 与 JS `===` 一致：`NaN !== NaN`，`0 === -0`。
            (KeyId::Number(left), KeyId::Number(right)) => left == right,
            (KeyId::Str(left), KeyId::Str(right)) => left == right,
            _ => false,
        }
    }
}

/// 解析后的映射键：JS 对象键文案 + YAML 值身份（查重只看身份，不看文案）。
#[derive(Clone, Debug)]
pub(super) struct KeyInfo {
    pub(super) text: String,
    pub(super) id: KeyId,
    /// 键 token 是否跨行（quoted 键可能跨行 → MULTILINE_IMPLICIT_KEY）。
    pub(super) multiline: bool,
    /// 键 token 起始位置（错误定位用）。
    pub(super) position: Position,
}

/// 从已解析值构造键信息（JS 键文案 + YAML 值身份）。
///
/// 返回的 `multiline`/`position` 是占位值；块映射的 key 由调用方用 token 信息覆盖，
/// flow 的 plain key 由 `resolve_plain_scalar_key` 另行提供 `Infinity`/`NaN` 文案。
pub(super) fn key_info_from_value(value: &Value) -> KeyInfo {
    let id = match value {
        Value::Null => KeyId::Null,
        Value::Bool(value) => KeyId::Bool(*value),
        Value::Number(number) => KeyId::Number(number.as_f64().unwrap_or(f64::NAN)),
        Value::String(value) => KeyId::Str(value.clone()),
        Value::Array(_) | Value::Object(_) => KeyId::Collection,
    };
    KeyInfo {
        text: stringify_key(value),
        id,
        multiline: false,
        position: (0, 0),
    }
}

/// `resolve_plain_scalar` + 映射键信息。
///
/// `serde_json::Value` 无法表示非有限数，值侧落为 `null`；但作为键时 TS 会得到
/// `String(Infinity) === "Infinity"`（`NaN` 同理），身份仍是 JS number。
pub(super) fn resolve_plain_scalar_key(text: &str) -> (Value, KeyInfo) {
    if INFINITY_RE.is_match(text) {
        let (text, value) = if text.starts_with('-') {
            ("-Infinity", f64::NEG_INFINITY)
        } else {
            ("Infinity", f64::INFINITY)
        };
        return (
            Value::Null,
            KeyInfo {
                text: text.to_string(),
                id: KeyId::Number(value),
                multiline: false,
                position: (0, 0),
            },
        );
    }
    if NAN_RE.is_match(text) {
        return (
            Value::Null,
            KeyInfo {
                text: "NaN".to_string(),
                id: KeyId::Number(f64::NAN),
                multiline: false,
                position: (0, 0),
            },
        );
    }
    if (FLOAT_RE.is_match(text) || INT_DECIMAL_RE.is_match(text))
        && let Ok(parsed) = text.parse::<f64>()
        && !parsed.is_finite()
    {
        // yaml 的 parseInt/parseFloat 对巨数返回 ±Infinity，`String(Infinity)` 作为 JS 键。
        let (text, identity) = if parsed < 0.0 {
            ("-Infinity", f64::NEG_INFINITY)
        } else if parsed.is_nan() {
            ("NaN", f64::NAN)
        } else {
            ("Infinity", f64::INFINITY)
        };
        return (
            Value::Null,
            KeyInfo {
                text: text.to_string(),
                id: KeyId::Number(identity),
                multiline: false,
                position: (0, 0),
            },
        );
    }
    let value = resolve_plain_scalar(text);
    let info = key_info_from_value(&value);
    (value, info)
}

/// JS 对象键的字符串化（`null` → `""`，数字走 `Number::toString`）。
///
/// JS 里所有数字都是 double：`String(n)` 用最短往返表示（`9223372036854775807` →
/// `"9223372036854776000"`）。`serde_json` 的 i64 只是存储形态，键文案必须走
/// [`kiana_json::js_num::format_js_number`]。
pub(super) fn stringify_key(value: &Value) -> String {
    // 顶层键的 JS 字符串化：`null` → `""`（`stringifyKey` 的 `jsKey === null` 分支）。
    if value.is_null() {
        return String::new();
    }
    stringify_key_in(value, false)
}

/// `in_map_value`：yaml 的节点字符串化对「隐式空值」的 Pair 值不写内容（`{ a: }`），
/// 而序列里的 `null` 写成 `null`。真正的源文本（`~`、`"quoted"` 等）无法从解析后的
/// `Value` 还原，这里做 best-effort（见模块文档）。
fn stringify_key_in(value: &Value, in_map_value: bool) -> String {
    match value {
        Value::Null => {
            if in_map_value {
                String::new()
            } else {
                "null".to_string()
            }
        }
        Value::Bool(value) => value.to_string(),
        Value::Number(number) => {
            if let Some(value) = number.as_f64() {
                kiana_json::js_num::format_js_number(value)
            } else {
                number.to_string()
            }
        }
        Value::String(value) => value.clone(),
        // 集合键在 yaml 包里用节点自身的流式表示字符串化（`[1]` → `"[ 1 ]"`）。
        Value::Array(items) => {
            if items.is_empty() {
                return "[]".to_string();
            }
            let inner: Vec<String> = items
                .iter()
                .map(|item| stringify_key_in(item, false))
                .collect();
            format!("[ {} ]", inner.join(", "))
        }
        Value::Object(map) => {
            if map.is_empty() {
                return "{}".to_string();
            }
            let inner: Vec<String> = map
                .iter()
                .map(|(key, value)| {
                    let value = stringify_key_in(value, true);
                    if value.is_empty() {
                        format!("{key}:")
                    } else {
                        format!("{key}: {value}")
                    }
                })
                .collect();
            format!("{{ {} }}", inner.join(", "))
        }
    }
}

/// JS 对象的键序：数组下标键（`0` .. `2^32-2`）按数值升序排在最前，其余保持插入序。
pub(super) fn js_order_object(map: Map<String, Value>) -> Map<String, Value> {
    fn array_index(key: &str) -> Option<u32> {
        if key == "0" {
            return Some(0);
        }
        let bytes = key.as_bytes();
        if bytes.is_empty() || !bytes[0].is_ascii_digit() || bytes[0] == b'0' {
            return None;
        }
        if !bytes.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let value: u64 = key.parse().ok()?;
        (value < 4_294_967_295).then_some(value as u32)
    }

    let mut indexed: Vec<(u32, String, Value)> = Vec::new();
    let mut others: Vec<(String, Value)> = Vec::new();
    for (key, value) in map {
        match array_index(&key) {
            Some(index) => indexed.push((index, key, value)),
            None => others.push((key, value)),
        }
    }
    if indexed.is_empty() {
        let mut result = Map::new();
        for (key, value) in others {
            result.insert(key, value);
        }
        return result;
    }
    indexed.sort_by_key(|(index, _, _)| *index);
    let mut result = Map::new();
    for (_, key, value) in indexed {
        result.insert(key, value);
    }
    for (key, value) in others {
        result.insert(key, value);
    }
    result
}
