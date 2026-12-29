use super::*;

pub(super) fn parse_usage(raw_usage: &Value, model: &Model) -> Usage {
    let prompt_tokens = number_or_zero(raw_usage.get("prompt_tokens"));
    let details = raw_usage.get("prompt_tokens_details");
    let reported_cached_tokens =
        number_or_zero(details.and_then(|details| details.get("cached_tokens")));
    let cache_write_tokens =
        number_or_zero(details.and_then(|details| details.get("cache_write_tokens")));
    let cache_read_tokens = if cache_write_tokens > 0.0 {
        non_negative(reported_cached_tokens - cache_write_tokens)
    } else {
        reported_cached_tokens
    };
    let input = non_negative(prompt_tokens - cache_read_tokens - cache_write_tokens);
    let output = number_or_zero(raw_usage.get("completion_tokens"));
    let cost_input = model.cost.input / 1_000_000.0 * input;
    let cost_output = model.cost.output / 1_000_000.0 * output;
    let cost_cache_read = model.cost.cache_read / 1_000_000.0 * cache_read_tokens;
    let cost_cache_write = model.cost.cache_write / 1_000_000.0 * cache_write_tokens;
    let mut usage = Usage {
        input: token_value(input),
        output: token_value(output),
        cache_read: token_value(cache_read_tokens),
        cache_read_evidence: None,
        cache_write: token_value(cache_write_tokens),
        cache_write1h: None,
        reasoning: None,
        total_tokens: token_value(input + output + cache_read_tokens + cache_write_tokens),
        cost: UsageCost {
            input: cost_input,
            output: cost_output,
            cache_read: cost_cache_read,
            cache_write: cost_cache_write,
            total: cost_input + cost_output + cost_cache_read + cost_cache_write,
            total_from_provider: Some(false),
        },
        web_search_requests: 0,
    };
    let reported = details
        .and_then(|details| details.get("cached_tokens"))
        .and_then(crate::api::usage_token_count)
        .is_some();
    let prompt = raw_usage
        .get("prompt_tokens")
        .and_then(crate::api::usage_token_count);
    if prompt.is_none()
        || (reported && usage.cache_read.saturating_add(usage.cache_write) > prompt.unwrap_or(0))
    {
        usage.cache_read_evidence = Some(crate::types::CacheReadEvidence {
            legacy_unknown: true,
            ..Default::default()
        });
    } else {
        usage.set_cache_read_evidence(reported);
    }
    usage
}
