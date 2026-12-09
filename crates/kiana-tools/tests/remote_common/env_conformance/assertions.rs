use serde_json::Value;

use super::types::EnvConformanceAssertions;

/// - `null` 与“键不存在”不同：期望 `null` 时实际值也必须是 `null`。
pub fn matches_subset(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => expected.iter().all(|(key, value)| {
            actual
                .get(key)
                .is_some_and(|found| matches_subset(found, value))
        }),
        (Value::Array(actual), Value::Array(expected)) => {
            actual.len() == expected.len()
                && actual
                    .iter()
                    .zip(expected.iter())
                    .all(|(actual, expected)| matches_subset(actual, expected))
        }
        _ => actual == expected,
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PanicAssertions;

impl EnvConformanceAssertions for PanicAssertions {
    fn ok(&self, value: bool, message: Option<&str>) {
        if !value {
            panic!("{}", message.unwrap_or("expected condition to hold"));
        }
    }

    fn strict_equal(&self, actual: &Value, expected: &Value) {
        if actual != expected {
            panic!("expected {actual} to be {expected}");
        }
    }

    fn deep_equal(&self, actual: &Value, expected: &Value) {
        if actual != expected {
            panic!("expected {actual} to equal {expected}");
        }
    }

    fn partial_deep_equal(&self, actual: &Value, expected: &Value) {
        if !matches_subset(actual, expected) {
            panic!("expected {actual} to match object {expected}");
        }
    }
}
