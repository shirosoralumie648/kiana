use super::*;
use serde_json::json;

#[test]
fn read_before_prompt_is_not_lost() {
    let model = Model::default();
    let mut output = AssistantMessage::default();
    let stream = AssistantMessageEventStream::new();
    let mut block = None;
    let mut calls = IndexMap::new();
    let mut receipt_state = ReceiptState::default();
    for event in [
        json!({"usage": {"num_cached_tokens": 800}}),
        json!({"usage": {"prompt_tokens": 1000}}),
    ] {
        handle_completion_event(
            &model,
            &mut output,
            &stream,
            &event,
            &mut block,
            &mut calls,
            &mut receipt_state,
        );
        if event["usage"].get("prompt_tokens").is_none() {
            assert!(
                output
                    .usage
                    .cache_read_evidence
                    .as_ref()
                    .unwrap()
                    .legacy_unknown
            );
        }
    }
    let evidence = output.usage.cache_read_evidence.unwrap();
    assert_eq!(
        (
            evidence.reported_read,
            evidence.reported_prompt,
            evidence.reported_requests
        ),
        (800, 1000, 1)
    );
}

#[test]
fn contradictory_read_is_clamped_for_cost_and_recovers_when_prompt_grows() {
    let mut model = Model::default();
    model.cost.input = 1_000_000.0;
    model.cost.cache_read = 2_000_000.0;
    let mut output = AssistantMessage::default();
    let stream = AssistantMessageEventStream::new();
    let mut block = None;
    let mut calls = IndexMap::new();
    let mut receipt_state = ReceiptState::default();

    handle_completion_event(
        &model,
        &mut output,
        &stream,
        &json!({"usage": {"prompt_tokens": 100, "num_cached_tokens": 800}}),
        &mut block,
        &mut calls,
        &mut receipt_state,
    );
    assert_eq!((output.usage.input, output.usage.cache_read), (0, 100));
    assert_eq!(output.usage.cost.total, 200.0);
    let evidence = output.usage.cache_read_evidence.as_ref().unwrap();
    assert!(evidence.legacy_unknown);
    assert_eq!(evidence.reported_requests, 0);

    handle_completion_event(
        &model,
        &mut output,
        &stream,
        &json!({"usage": {"prompt_tokens": 1000}}),
        &mut block,
        &mut calls,
        &mut receipt_state,
    );
    assert_eq!((output.usage.input, output.usage.cache_read), (200, 800));
    assert_eq!(output.usage.cost.total, 1800.0);
    let evidence = output.usage.cache_read_evidence.unwrap();
    assert!(!evidence.legacy_unknown);
    assert_eq!(
        (
            evidence.reported_read,
            evidence.reported_prompt,
            evidence.reported_requests
        ),
        (800, 1000, 1),
    );
}
