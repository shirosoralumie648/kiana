use super::*;

#[derive(Default)]
pub(super) struct ReceiptState {
    prompt: Option<u64>,
    read: Option<u64>,
}

pub(super) fn merge_usage(
    model: &Model,
    output: &mut AssistantMessage,
    chunk: &Value,
    state: &mut ReceiptState,
) {
    if let Some(usage) = chunk.get("usage").filter(|value| value.is_object()) {
        if let Some(prompt) = usage
            .get("prompt_tokens")
            .and_then(crate::api::usage_token_count)
        {
            state.prompt = Some(prompt);
        }
        let read = [
            &["promptTokensDetails", "cachedTokens"][..],
            &["prompt_tokens_details", "cached_tokens"][..],
            &["promptTokenDetails", "cachedTokens"][..],
            &["prompt_token_details", "cached_tokens"][..],
            &["numCachedTokens"][..],
            &["num_cached_tokens"][..],
        ]
        .iter()
        .find_map(|path| {
            path.iter()
                .try_fold(usage, |value, key| value.get(*key))
                .and_then(crate::api::usage_token_count)
        });
        if read.is_some() {
            state.read = read;
        }
        let prompt = state.prompt.unwrap_or(0);
        output.usage.cache_read = match state.prompt {
            Some(prompt) => state.read.unwrap_or(0).min(prompt),
            None => state.read.unwrap_or(0),
        };
        output.usage.input = prompt.saturating_sub(output.usage.cache_read);
        if let Some(count) = usage
            .get("completion_tokens")
            .and_then(crate::api::usage_token_count)
        {
            output.usage.output = count;
        }
        output.usage.cache_write = 0;
        let total = json_number_or_zero(usage.get("total_tokens"));
        output.usage.total_tokens = if total != 0.0 {
            total as u64
        } else {
            prompt.saturating_add(output.usage.output)
        };
        if state.prompt.is_none() || state.read.is_some_and(|read| read > prompt) {
            output.usage.cache_read_evidence = Some(crate::types::CacheReadEvidence {
                legacy_unknown: true,
                ..Default::default()
            });
        } else {
            output.usage.set_cache_read_evidence(state.read.is_some());
        }
        calculate_cost(model, &mut output.usage);
    }
}

#[cfg(test)]
#[path = "mistral_conversations_cache_evidence_tests.rs"]
mod cache_evidence_tests;
