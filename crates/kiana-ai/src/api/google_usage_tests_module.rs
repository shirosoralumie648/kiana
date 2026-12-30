use super::*;

#[cfg(test)]
#[path = "google_shared_cache_evidence_tests.rs"]
mod cache_evidence_tests;

#[derive(Default)]
pub(crate) struct GoogleUsageState {
    pub(super) cache_prompt: Option<u64>,
    pub(super) cache_read_reported: bool,
}

pub fn handle_google_chunk(
    model: &Model,
    output: &mut crate::types::AssistantMessage,
    stream: &crate::event_stream::AssistantMessageEventStream,
    state: &mut GoogleStreamState,
    chunk: &Value,
) -> Result<(), AiError> {
    let previous = output.usage.clone();
    let mut usage_state = GoogleUsageState::default();
    let result =
        handle_google_chunk_with_usage_state(model, output, stream, state, &mut usage_state, chunk);
    if let Some(usage) = chunk.get("usageMetadata").filter(|value| value.is_object()) {
        let prompt = usage
            .get("promptTokenCount")
            .and_then(crate::api::usage_token_count);
        let read = usage
            .get("cachedContentTokenCount")
            .and_then(crate::api::usage_token_count);
        if prompt.is_none() || read.is_none() {
            if prompt.is_none() {
                output.usage.input = previous.input;
            }
            if read.is_none() {
                output.usage.cache_read = previous.cache_read;
                if let Some(prompt) = prompt {
                    output.usage.input = prompt.saturating_sub(previous.cache_read);
                }
            } else if prompt.is_none()
                && previous
                    .cache_read_evidence
                    .as_ref()
                    .is_some_and(|evidence| !evidence.legacy_unknown)
            {
                let previous_prompt = previous.input.saturating_add(previous.cache_read);
                output.usage.input = previous_prompt.saturating_sub(output.usage.cache_read);
            }
            if usage
                .get("totalTokenCount")
                .and_then(crate::api::usage_token_count)
                .is_none()
            {
                output.usage.total_tokens = previous.total_tokens;
            }
            output.usage.cache_read_evidence = Some(crate::types::CacheReadEvidence {
                legacy_unknown: true,
                ..Default::default()
            });
            crate::models::calculate_cost(model, &mut output.usage);
        }
    }
    result
}
