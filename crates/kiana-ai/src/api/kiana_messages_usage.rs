//! Kiana Messages 的 `usage` JSON 解析。
//!
//! 从 `kiana_messages` 拆出，保持主文件在架构行数限制内。

use serde_json::Value;

use crate::types::{Usage, UsageCost};

/// `usage` JSON → [`Usage`]（缺字段按 0）。
///
/// 计数类字段只接受有限非负数：缺失、负数、非数字都按 0（TS 类型上这些字段是必填
/// number，这里是防御性收敛）。`cacheWrite1h`/`reasoning` 缺省为 `None`；`cost` 里的数字
/// 不做过滤（与 TS 一样原样取 number）。协议允许可选的 `cost.totalFromProvider`
/// （`docs/wiki/reference/spec/ai-core.md` 的 `Usage` 定义），但本函数不读取它，恒为 `None`；TS 的 `done`
/// 处理器把 `event.usage` 整体赋给 partial，会原样保留该字段——这是与 TS 的差异。
pub(super) fn usage_from_json(value: Option<&Value>) -> Usage {
    let object = value.and_then(Value::as_object);
    let number = |key: &str| {
        object
            .and_then(|object| object.get(key))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value as u64)
            .unwrap_or(0)
    };
    let optional_number = |key: &str| {
        object
            .and_then(|object| object.get(key))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value as u64)
    };
    let cost_object = object
        .and_then(|object| object.get("cost"))
        .and_then(Value::as_object);
    let cost_number = |key: &str| {
        cost_object
            .and_then(|cost| cost.get(key))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    };
    Usage {
        input: number("input"),
        output: number("output"),
        cache_read: number("cacheRead"),
        cache_write: number("cacheWrite"),
        cache_write1h: optional_number("cacheWrite1h"),
        reasoning: optional_number("reasoning"),
        total_tokens: number("totalTokens"),
        cost: UsageCost {
            input: cost_number("input"),
            output: cost_number("output"),
            cache_read: cost_number("cacheRead"),
            cache_write: cost_number("cacheWrite"),
            total: cost_number("total"),
            total_from_provider: None,
        },
        cache_read_evidence: object
            .and_then(|object| object.get("cacheReadEvidence"))
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        web_search_requests: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::usage_from_json;
    use serde_json::json;

    #[test]
    fn cache_evidence_round_trips_and_legacy_remains_unknown() {
        let legacy = json!({"input": 1000, "cacheRead": 0});
        assert!(usage_from_json(Some(&legacy)).cache_read_evidence.is_none());
        let current = json!({"input": 200, "cacheRead": 800,
            "cacheReadEvidence": {"reportedRead": 800, "reportedPrompt": 1000,
                "reportedRequests": 1, "unreportedRequests": 0, "legacyUnknown": false}});
        let evidence = usage_from_json(Some(&current)).cache_read_evidence.unwrap();
        assert_eq!(
            (evidence.reported_read, evidence.reported_prompt),
            (800, 1000)
        );
    }
}
