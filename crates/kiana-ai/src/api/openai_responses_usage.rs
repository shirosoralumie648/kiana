use super::*;

pub(super) fn apply_usage(response: &Value, output: &mut AssistantMessage) {
    if let Some(usage) = field(response, "usage").filter(|value| truthy(Some(value))) {
        let input_details = field(usage, "input_tokens_details");
        let reported_read = input_details
            .and_then(|details| field(details, "cached_tokens"))
            .and_then(crate::api::usage_token_count);
        let cached_tokens = reported_read.unwrap_or(0);
        let cache_write_tokens =
            usage_count(input_details.and_then(|details| field(details, "cache_write_tokens")));
        let input_tokens = usage_count(field(usage, "input_tokens"));
        // input 与 total_tokens 口径不同：input 扣除缓存命中与缓存写入（两者单列），
        // total_tokens 直接采用 provider 报的值。
        let input =
            (i128::from(input_tokens) - i128::from(cached_tokens) - i128::from(cache_write_tokens))
                .max(0) as u64;
        output.usage = Usage {
            input,
            output: usage_count(field(usage, "output_tokens")),
            cache_read: cached_tokens,
            cache_read_evidence: None,
            cache_write: cache_write_tokens,
            cache_write1h: None,
            reasoning: Some(usage_count(
                field(usage, "output_tokens_details")
                    .and_then(|details| field(details, "reasoning_tokens")),
            )),
            total_tokens: usage_count(field(usage, "total_tokens")),
            cost: UsageCost::default(),
            web_search_requests: web_search::responses_web_search_requests(usage),
        };
        if field(usage, "input_tokens")
            .and_then(crate::api::usage_token_count)
            .is_none()
            || (reported_read.is_some()
                && cached_tokens.saturating_add(cache_write_tokens) > input_tokens)
        {
            output.usage.cache_read_evidence = Some(crate::types::CacheReadEvidence {
                legacy_unknown: true,
                ..Default::default()
            });
        } else {
            output
                .usage
                .set_cache_read_evidence(reported_read.is_some());
        }
    }
}
