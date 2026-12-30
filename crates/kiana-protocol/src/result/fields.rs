//! Field parsing helpers shared by result deserialization.

use super::*;

use serde_json::Number;

pub(super) fn finite_number(value: f64) -> Value {
    Value::Number(Number::from_f64(value).unwrap_or_else(|| Number::from(0)))
}

pub(super) fn object_at<'a>(
    value: Option<&'a Value>,
    field: &'static str,
) -> Result<&'a Map<String, Value>, ProtocolError> {
    value
        .and_then(Value::as_object)
        .ok_or_else(|| ProtocolError::invalid_type(field, "an object", value))
}

pub(super) fn required_number(
    object: &Map<String, Value>,
    key: &'static str,
) -> Result<f64, ProtocolError> {
    let value = object.get(key);
    value
        .and_then(Value::as_f64)
        .ok_or_else(|| ProtocolError::invalid_type(key, "a number", value))
}

pub(super) fn optional_value<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    object.get(key).filter(|value| !value.is_null())
}

pub(super) fn optional_field<'a, T: Deserialize<'a>>(
    object: &'a Map<String, Value>,
    field: &'static str,
    expected: &'static str,
) -> Result<Option<T>, ProtocolError> {
    optional_value(object, field)
        .map(|value| {
            T::deserialize(value).map_err(|_| ProtocolError::UnexpectedFieldValue {
                field: field.into(),
                expected,
            })
        })
        .transpose()
}

pub(super) fn required_count(
    object: &Map<String, Value>,
    key: &'static str,
) -> Result<u64, ProtocolError> {
    let value = object.get(key);
    if let Some(count) = value.and_then(Value::as_u64) {
        return Ok(count);
    }
    // JS 数字超过 2^53 时以浮点表示，u64 的最高端会舍入到 2^64。
    let expected = "an unsigned 64-bit integer";
    let count = value
        .and_then(Value::as_f64)
        .ok_or_else(|| ProtocolError::invalid_type(key, expected, value))?;
    if count.fract() == 0.0 && (0.0..=u64::MAX as f64).contains(&count) {
        Ok(count as u64)
    } else {
        Err(ProtocolError::UnexpectedFieldValue {
            field: key.into(),
            expected,
        })
    }
}
