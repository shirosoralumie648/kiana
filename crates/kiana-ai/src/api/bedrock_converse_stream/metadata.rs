use super::*;

/// 处理 `metadata`：把 usage 写进消息并计算费用。
///
/// 缺失或非有限数的字段按 0 处理。`totalTokens` 缺失/为 0 时用 input+output 估算。
/// `cacheDetails` 里 `ttl == "1h"` 的条目累加成 `cache_write1h`（计费时按 2 倍 input，
/// 见 `calculate_cost`）。
///
/// 副作用：直接覆盖 `output.usage` 的相关字段并调用 `calculate_cost`。
#[derive(Default)]
pub(crate) struct ReceiptState {
    input_reported: bool,
    read_reported: bool,
}

pub(super) fn handle_metadata(
    event: &Value,
    model: &Model,
    output: &mut AssistantMessage,
    state: &mut ReceiptState,
) {
    let Some(usage) = event.get("usage") else {
        return;
    };
    let number = |key: &str| {
        usage
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .unwrap_or(0.0)
    };
    let prompt_reported = usage
        .get("inputTokens")
        .and_then(crate::api::usage_token_count)
        .is_some();
    state.input_reported |= prompt_reported;
    let reported = usage
        .get("cacheReadInputTokens")
        .and_then(crate::api::usage_token_count);
    if let Some(value) = usage
        .get("inputTokens")
        .and_then(crate::api::usage_token_count)
    {
        output.usage.input = value;
    }
    if let Some(value) = usage
        .get("outputTokens")
        .and_then(crate::api::usage_token_count)
    {
        output.usage.output = value;
    }
    if let Some(value) = reported {
        output.usage.cache_read = value;
    }
    if let Some(value) = usage
        .get("cacheWriteInputTokens")
        .and_then(crate::api::usage_token_count)
    {
        output.usage.cache_write = value;
    }
    // 1h 缓存写入量按明细里的 ttl 统计；没有 cacheDetails 时保持 None。
    if usage
        .get("cacheDetails")
        .and_then(Value::as_array)
        .is_some()
    {
        output.usage.cache_write1h =
            usage
                .get("cacheDetails")
                .and_then(Value::as_array)
                .map(|details| {
                    details
                        .iter()
                        .filter(|detail| detail.get("ttl").and_then(Value::as_str) == Some("1h"))
                        .map(|detail| {
                            detail
                                .get("inputTokens")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0) as u64
                        })
                        .sum()
                });
    }
    let total = number("totalTokens");
    // TS 的 `totalTokens || input + output`：0 与缺失都走求和。
    output.usage.total_tokens = if total != 0.0 {
        total as u64
    } else {
        output.usage.input + output.usage.output
    };
    state.read_reported |= reported.is_some();
    if !state.input_reported {
        output.usage.cache_read_evidence = Some(crate::types::CacheReadEvidence {
            legacy_unknown: true,
            ..Default::default()
        });
    } else {
        output.usage.set_cache_read_evidence(state.read_reported);
    }
    // 费用依赖 cache_write1h，必须在 usage 全部写完后计算。
    calculate_cost(model, &mut output.usage);
}
