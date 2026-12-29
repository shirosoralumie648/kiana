use serde_json::Value;

const MAX_SAFE_JSON_INTEGER: u64 = (1 << 53) - 1;

pub(super) fn contains_large_integer(value: &Value) -> bool {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Number(number) => {
                if number
                    .as_u64()
                    .is_some_and(|value| value > MAX_SAFE_JSON_INTEGER)
                    || number
                        .as_i64()
                        .is_some_and(|value| value < -(MAX_SAFE_JSON_INTEGER as i64))
                {
                    return true;
                }
            }
            Value::Array(values) => pending.extend(values),
            Value::Object(values) => pending.extend(values.values()),
            _ => {}
        }
    }
    false
}
