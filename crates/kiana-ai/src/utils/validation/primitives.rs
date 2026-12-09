//! JSON Schema 原始类型的强制转换。

use serde_json::Value;

/// `String(value)`（`coercePrimitiveByType` 的 `string` 分支）。
fn js_to_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => {
            kiana_json::js_num::format_js_number(number.as_f64().unwrap_or(f64::NAN))
        }
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => kiana_json::js_string::js_string(Some(value)),
    }
}

/// `coercePrimitiveByType(value, type)`：按 `schema_type` 逐分支强制转换；各分支的转换语义是当前稳定契约（见 spec §2.2.28），改动需同步测试。
pub(crate) fn coerce_primitive_by_type(value: Value, schema_type: &str) -> Value {
    match schema_type {
        "number" => {
            if value.is_null() {
                return Value::from(0);
            }
            if let Value::String(text) = &value
                && !kiana_json::js_string::js_trim(text).is_empty()
            {
                let parsed = kiana_json::js_num::parse_js_number(text);
                if parsed.is_finite() {
                    return number_value(parsed);
                }
            }
            match value {
                Value::Bool(flag) => Value::from(if flag { 1 } else { 0 }),
                other => other,
            }
        }
        "integer" => {
            if value.is_null() {
                return Value::from(0);
            }
            if let Value::String(text) = &value
                && !kiana_json::js_string::js_trim(text).is_empty()
            {
                let parsed = kiana_json::js_num::parse_js_number(text);
                if kiana_json::js_num::is_js_integer(parsed) {
                    return number_value(parsed);
                }
            }
            match value {
                Value::Bool(flag) => Value::from(if flag { 1 } else { 0 }),
                other => other,
            }
        }
        "boolean" => {
            if value.is_null() {
                return Value::Bool(false);
            }
            match &value {
                Value::String(text) if text == "true" => Value::Bool(true),
                Value::String(text) if text == "false" => Value::Bool(false),
                Value::Number(number) => {
                    let number = number.as_f64().unwrap_or(f64::NAN);
                    if number == 1.0 {
                        Value::Bool(true)
                    } else if number == 0.0 {
                        Value::Bool(false)
                    } else {
                        value
                    }
                }
                _ => value,
            }
        }
        "string" => {
            if value.is_null() {
                return Value::String(String::new());
            }
            match &value {
                Value::Number(_) | Value::Bool(_) => Value::String(js_to_string(&value)),
                _ => value,
            }
        }
        "null" => match &value {
            // TS 用 `===`：空串、`0`、`false` 都命中（`0`/`false` 与 `""` 一样被折叠）。
            Value::String(text) if text.is_empty() => Value::Null,
            Value::Number(number) if number.as_f64() == Some(0.0) => Value::Null,
            Value::Bool(false) => Value::Null,
            _ => value,
        },
        _ => value,
    }
}

/// 把 `f64` 写成 JSON 数字（整数保持整数形态，`-0` 保持 `-0.0`）。
pub(crate) fn number_value(number: f64) -> Value {
    if number.is_finite()
        && kiana_json::js_num::is_js_integer(number)
        && number.abs() <= 9_007_199_254_740_992.0
    {
        if number == 0.0 && number.is_sign_negative() {
            return Value::Number(serde_json::Number::from_f64(-0.0).expect("finite"));
        }
        return Value::from(number as i64);
    }
    Value::Number(
        serde_json::Number::from_f64(number).unwrap_or_else(|| serde_json::Number::from(0)),
    )
}
