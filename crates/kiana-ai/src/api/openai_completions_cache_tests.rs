use super::*;
use serde_json::json;

const FIXTURE: &str = include_str!("../../tests/fixtures/api-openai/conversions.json");

#[test]
fn cache_read_receipts_distinguish_missing_zero_fallback_and_stream_fragments() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture parses");
    let model: Model = serde_json::from_value(fixture["completionsModel"].clone()).expect("model");
    for raw in [
        json!({"prompt_tokens": 1000}),
        json!({"prompt_tokens": 1000, "prompt_tokens_details": {}}),
        json!({"prompt_tokens": 1000, "prompt_tokens_details": {"cached_tokens": null}}),
    ] {
        let evidence = parse_chunk_usage(&raw, &model).cache_read_evidence.unwrap();
        assert_eq!(evidence.unreported_requests, 1);
        assert_eq!(evidence.reported_requests, 0);
    }
    let zero = parse_chunk_usage(
        &json!({"prompt_tokens": 1000, "prompt_tokens_details": {"cached_tokens": 0}}),
        &model,
    );
    assert_eq!(zero.cache_read_evidence.unwrap().reported_prompt, 1000);
    let raw = json!({"prompt_tokens": 1000, "prompt_tokens_details": {"cached_tokens": null, "cache_write_tokens": 100}, "prompt_cache_hit_tokens": 800});
    let mut receipt_state = ReceiptState::default();
    let first = merge_chunk_usage(&raw, &model, &Usage::default(), &mut receipt_state);
    let evidence = first.cache_read_evidence.as_ref().unwrap();
    assert_eq!(
        (
            evidence.reported_read,
            evidence.reported_prompt,
            evidence.reported_requests
        ),
        (800, 1000, 1)
    );
    assert_eq!(first.cache_write, 100);
    let repeated = merge_chunk_usage(&raw, &model, &first, &mut receipt_state);
    let delta = merge_chunk_usage(
        &json!({"completion_tokens": 50}),
        &model,
        &repeated,
        &mut receipt_state,
    );
    let evidence = delta.cache_read_evidence.unwrap();
    assert_eq!(
        (
            evidence.reported_read,
            evidence.reported_prompt,
            evidence.reported_requests
        ),
        (800, 1000, 1)
    );
    assert_eq!(delta.output, 50);
    let fallback = parse_chunk_usage(
        &json!({"prompt_tokens": 100, "prompt_tokens_details": {"cached_tokens": "bad"}, "cached_tokens": 10}),
        &model,
    );
    assert_eq!(fallback.cache_read_evidence.unwrap().reported_read, 10);
}

#[test]
fn stream_defers_unknown_or_contradictory_prompt_coverage() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let model: Model = serde_json::from_value(fixture["completionsModel"].clone()).unwrap();
    let mut state = ReceiptState::default();
    let read_only = merge_chunk_usage(
        &json!({"prompt_tokens_details": {"cached_tokens": 800}}),
        &model,
        &Usage::default(),
        &mut state,
    );
    let evidence = read_only.cache_read_evidence.as_ref().unwrap();
    assert!(evidence.legacy_unknown);
    assert_eq!(evidence.reported_requests, 0);
    let completed = merge_chunk_usage(
        &json!({"prompt_tokens": 1000}),
        &model,
        &read_only,
        &mut state,
    );
    let evidence = completed.cache_read_evidence.as_ref().unwrap();
    assert_eq!(
        (evidence.reported_read, evidence.reported_prompt),
        (800, 1000)
    );
    let contradiction = merge_chunk_usage(
        &json!({"prompt_tokens": 100}),
        &model,
        &completed,
        &mut state,
    );
    let evidence = contradiction.cache_read_evidence.unwrap();
    assert!(evidence.legacy_unknown);
    assert_eq!(evidence.reported_requests, 0);
    let mut zero_state = ReceiptState::default();
    let zero = merge_chunk_usage(
        &json!({"prompt_tokens_details": {"cached_tokens": 0}}),
        &model,
        &Usage::default(),
        &mut zero_state,
    );
    let zero = merge_chunk_usage(
        &json!({"prompt_tokens": 100}),
        &model,
        &zero,
        &mut zero_state,
    );
    assert_eq!(zero.cache_read_evidence.unwrap().reported_requests, 1);
}
