use super::*;

/// `parseChunkUsage(rawUsage, model)`。
///
/// 兼容三种 usage 形状：OpenAI 的 `prompt_tokens_details.cached_tokens`、DeepSeek 的
/// `prompt_cache_hit_tokens`、顶层 `cached_tokens`（按此顺序取第一个非 `null` 值）。
/// `input` 是 `prompt_tokens` 扣除缓存命中与缓存写入后的净值（下限 0），`total_tokens`
/// 再把三者加回来；这与「只扣 cache read」的实现不同，不能随手改。
/// 最后调用 `calculate_cost` 计算费用；OpenRouter 模型还会用 provider 上报的 cost 覆盖
/// （见 `apply_open_router_accounting`）。
pub(super) fn parse_chunk_usage(raw_usage: &Value, model: &Model) -> Usage {
    let prompt_tokens = js_number_or_zero(raw_usage.get("prompt_tokens"));
    let prompt_details = raw_usage.get("prompt_tokens_details");
    let reported_read = [
        prompt_details.and_then(|details| details.get("cached_tokens")),
        raw_usage.get("prompt_cache_hit_tokens"),
        raw_usage.get("cached_tokens"),
    ]
    .into_iter()
    .flatten()
    .find_map(crate::api::usage_token_count);
    let cache_read_tokens = reported_read.unwrap_or(0) as f64;
    let cache_write_tokens =
        js_number_or_zero(prompt_details.and_then(|details| details.get("cache_write_tokens")));
    let input = (prompt_tokens - cache_read_tokens - cache_write_tokens).max(0.0);
    let output_tokens = js_number_or_zero(raw_usage.get("completion_tokens"));
    let reasoning_tokens = js_number_or_zero(
        raw_usage
            .get("completion_tokens_details")
            .and_then(|details| details.get("reasoning_tokens")),
    );
    let mut usage = Usage {
        input: non_negative_u64(input),
        output: non_negative_u64(output_tokens),
        cache_read: non_negative_u64(cache_read_tokens),
        cache_read_evidence: None,
        cache_write: non_negative_u64(cache_write_tokens),
        cache_write1h: None,
        reasoning: Some(non_negative_u64(reasoning_tokens)),
        total_tokens: non_negative_u64(
            input + output_tokens + cache_read_tokens + cache_write_tokens,
        ),
        cost: UsageCost::default(),
        web_search_requests: 0,
    };
    usage.set_cache_read_evidence(reported_read.is_some());
    calculate_cost(model, &mut usage);
    if is_open_router_model(&model.provider, &model.base_url) {
        apply_open_router_accounting(&mut usage, raw_usage);
    }
    usage
}

#[derive(Default)]
pub(super) struct ReceiptState {
    prompt: Option<u64>,
    read_reported: bool,
}

/// Merge cumulative streaming receipts without counting each fragment as a request.
pub(super) fn merge_chunk_usage(
    raw: &Value,
    model: &Model,
    previous: &Usage,
    state: &mut ReceiptState,
) -> Usage {
    let mut usage = parse_chunk_usage(raw, model);
    let reported = usage
        .cache_read_evidence
        .as_ref()
        .is_some_and(|evidence| evidence.reported_requests > 0);
    if !reported && state.read_reported {
        usage.cache_read = previous.cache_read;
    }
    state.read_reported |= reported;
    let details = raw.get("prompt_tokens_details");
    if details
        .and_then(|v| v.get("cache_write_tokens"))
        .and_then(crate::api::usage_token_count)
        .is_none()
    {
        usage.cache_write = previous.cache_write;
    }
    if let Some(prompt) = raw
        .get("prompt_tokens")
        .and_then(crate::api::usage_token_count)
    {
        state.prompt = Some(prompt);
    }
    let prompt = state.prompt.unwrap_or(0);
    usage.input = prompt
        .saturating_sub(usage.cache_read)
        .saturating_sub(usage.cache_write);
    if raw
        .get("completion_tokens")
        .and_then(crate::api::usage_token_count)
        .is_none()
    {
        usage.output = previous.output;
    }
    if raw
        .get("completion_tokens_details")
        .and_then(|details| details.get("reasoning_tokens"))
        .and_then(crate::api::usage_token_count)
        .is_none()
    {
        usage.reasoning = previous.reasoning;
    }
    usage.total_tokens = usage
        .input
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write)
        .saturating_add(usage.output);
    if state.prompt.is_none()
        || (state.read_reported && usage.cache_read.saturating_add(usage.cache_write) > prompt)
    {
        usage.cache_read_evidence = Some(crate::types::CacheReadEvidence {
            legacy_unknown: true,
            ..Default::default()
        });
    } else {
        usage.set_cache_read_evidence(state.read_reported);
    }
    calculate_cost(model, &mut usage);
    if is_open_router_model(&model.provider, &model.base_url) {
        apply_open_router_accounting(&mut usage, raw);
        if usage.cost.total_from_provider != Some(true)
            && previous.cost.total_from_provider == Some(true)
        {
            usage.cost.total = previous.cost.total;
            usage.cost.total_from_provider = previous.cost.total_from_provider;
        }
    }
    usage
}

#[cfg(test)]
#[path = "openai_completions_cache_tests.rs"]
mod cache_evidence_tests;
