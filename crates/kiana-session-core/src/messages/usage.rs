//! Lenient usage projection for custom messages.

use kiana_ai::types::{JsonValue, Usage, UsageCost};

/// 宽松 `Usage`：缺失/非数字字段按 0 处理（Rust 的 `Usage` 是 `u64`，无法表示 TS 的 `NaN`）。
///
/// 例外是 `cacheWrite1h` 与 `reasoning` 两个可选 token 字段：键缺失时保留 `None`，键存在
/// 但不可解析时才是 0。
pub(super) fn lenient_usage(value: Option<&JsonValue>) -> Usage {
    let object = value.and_then(JsonValue::as_object);
    let cost = object
        .and_then(|object| object.get("cost"))
        .and_then(JsonValue::as_object);
    Usage {
        input: usage_token(object, "input"),
        output: usage_token(object, "output"),
        cache_read: usage_token(object, "cacheRead"),
        cache_write: usage_token(object, "cacheWrite"),
        cache_write1h: usage_optional_token(object, "cacheWrite1h"),
        reasoning: usage_optional_token(object, "reasoning"),
        total_tokens: usage_token(object, "totalTokens"),
        cost: UsageCost {
            input: usage_cost(cost, "input"),
            output: usage_cost(cost, "output"),
            cache_read: usage_cost(cost, "cacheRead"),
            cache_write: usage_cost(cost, "cacheWrite"),
            total: usage_cost(cost, "total"),
            total_from_provider: cost
                .and_then(|cost| cost.get("totalFromProvider"))
                .and_then(JsonValue::as_bool),
        },
        cache_read_evidence: object
            .and_then(|object| object.get("cacheReadEvidence"))
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        web_search_requests: usage_token(object, "webSearchRequests").min(u32::MAX as u64) as u32,
    }
}

/// 宽松 token 字段：非负有限数字取整，其余（缺省/`null`/字符串…）为 0。
fn usage_token(object: Option<&serde_json::Map<String, JsonValue>>, key: &str) -> u64 {
    usage_optional_token(object, key).unwrap_or(0)
}

/// 宽松可选 token 字段：缺失视为 `None`；存在但不可解析视为 0（保留键）。
fn usage_optional_token(
    object: Option<&serde_json::Map<String, JsonValue>>,
    key: &str,
) -> Option<u64> {
    let value = object?.get(key)?;
    if value.is_null() {
        return Some(0);
    }
    let number = value.as_f64().unwrap_or(0.0);
    Some(if number.is_finite() && number > 0.0 {
        number.trunc() as u64
    } else {
        0
    })
}

/// 宽松 cost 字段：缺失/不可解析为 0（TS 的 `undefined` 会得到 `NaN`，Rust 无法表示）。
fn usage_cost(cost: Option<&serde_json::Map<String, JsonValue>>, key: &str) -> f64 {
    cost.and_then(|cost| cost.get(key))
        .and_then(JsonValue::as_f64)
        .unwrap_or(0.0)
}
