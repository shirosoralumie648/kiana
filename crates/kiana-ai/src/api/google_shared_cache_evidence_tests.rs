use super::*;
use serde_json::json;

#[test]
fn usage_fragments_preserve_cache_read_and_accept_zero() {
    let model = Model::default();
    let mut output = crate::types::AssistantMessage::default();
    let stream = crate::event_stream::AssistantMessageEventStream::new();
    let mut state = GoogleStreamState::default();
    let mut usage_state = GoogleUsageState::default();
    for chunk in [
        json!({"usageMetadata": {"promptTokenCount": 1000, "cachedContentTokenCount": 800}}),
        json!({"usageMetadata": {"candidatesTokenCount": 20}}),
    ] {
        handle_google_chunk_with_usage_state(
            &model,
            &mut output,
            &stream,
            &mut state,
            &mut usage_state,
            &chunk,
        )
        .unwrap();
    }
    let evidence = output.usage.cache_read_evidence.as_ref().unwrap();
    assert_eq!(
        (
            evidence.reported_read,
            evidence.reported_prompt,
            evidence.reported_requests
        ),
        (800, 1000, 1)
    );
    handle_google_chunk_with_usage_state(
        &model,
        &mut output,
        &stream,
        &mut state,
        &mut usage_state,
        &json!({"usageMetadata": {"cachedContentTokenCount": 0}}),
    )
    .unwrap();
    assert_eq!(output.usage.cache_read_evidence.unwrap().reported_read, 0);
}

#[test]
fn cache_before_prompt_and_contradiction_are_not_counted() {
    let model = Model::default();
    let mut output = crate::types::AssistantMessage::default();
    let stream = crate::event_stream::AssistantMessageEventStream::new();
    let mut state = GoogleStreamState::default();
    let mut usage_state = GoogleUsageState::default();
    handle_google_chunk_with_usage_state(
        &model,
        &mut output,
        &stream,
        &mut state,
        &mut usage_state,
        &json!({"usageMetadata": {"cachedContentTokenCount": 800}}),
    )
    .unwrap();
    assert!(
        output
            .usage
            .cache_read_evidence
            .as_ref()
            .unwrap()
            .legacy_unknown
    );
    handle_google_chunk_with_usage_state(
        &model,
        &mut output,
        &stream,
        &mut state,
        &mut usage_state,
        &json!({"usageMetadata": {"promptTokenCount": 1000}}),
    )
    .unwrap();
    assert_eq!(
        output
            .usage
            .cache_read_evidence
            .as_ref()
            .unwrap()
            .reported_prompt,
        1000
    );
    handle_google_chunk_with_usage_state(
        &model,
        &mut output,
        &stream,
        &mut state,
        &mut usage_state,
        &json!({"usageMetadata": {"promptTokenCount": 100}}),
    )
    .unwrap();
    assert!(output.usage.cache_read_evidence.unwrap().legacy_unknown);
}

#[test]
fn public_wrapper_keeps_partial_receipt_unknown_and_preserves_totals() {
    let model = Model::default();
    let mut output = crate::types::AssistantMessage::default();
    let stream = crate::event_stream::AssistantMessageEventStream::new();
    let mut state = GoogleStreamState {
        current_block: None,
    };
    handle_google_chunk(&model, &mut output, &stream, &mut state, &json!({"usageMetadata": {"promptTokenCount": 1000, "cachedContentTokenCount": 800, "totalTokenCount": 1010}})).unwrap();
    handle_google_chunk(
        &model,
        &mut output,
        &stream,
        &mut state,
        &json!({"usageMetadata": {"candidatesTokenCount": 20}}),
    )
    .unwrap();
    assert_eq!(
        (
            output.usage.input,
            output.usage.cache_read,
            output.usage.total_tokens
        ),
        (200, 800, 1010)
    );
    assert!(output.usage.cache_read_evidence.unwrap().legacy_unknown);
}

#[test]
fn public_wrapper_prompt_only_keeps_cached_input_separate() {
    let model = Model::default();
    let mut output = crate::types::AssistantMessage::default();
    let stream = crate::event_stream::AssistantMessageEventStream::new();
    let mut state = GoogleStreamState {
        current_block: None,
    };
    handle_google_chunk(
        &model,
        &mut output,
        &stream,
        &mut state,
        &json!({"usageMetadata": {"promptTokenCount": 1000, "cachedContentTokenCount": 800}}),
    )
    .unwrap();
    handle_google_chunk(
        &model,
        &mut output,
        &stream,
        &mut state,
        &json!({"usageMetadata": {"promptTokenCount": 1000}}),
    )
    .unwrap();
    assert_eq!((output.usage.input, output.usage.cache_read), (200, 800));
    assert!(output.usage.cache_read_evidence.unwrap().legacy_unknown);
}
