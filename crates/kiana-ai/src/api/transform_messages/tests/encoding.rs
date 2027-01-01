//! Compare the borrowed encoder input to the complete history transformation.

use super::*;
use serde_json::json;
use std::borrow::Cow;

fn result(id: &str) -> Message {
    serde_json::from_value(json!({
        "role":"toolResult", "toolCallId":id, "toolName":"read",
        "content":[{"type":"text","text":"result"}], "isError":false, "timestamp":2
    }))
    .expect("valid tool result")
}

fn call(id: &str) -> Value {
    json!({"type":"toolCall", "id":id, "name":"read", "arguments":{"path":"file"}})
}

fn batch() -> Vec<Message> {
    let system = serde_json::from_value(json!({
        "role":"system", "content":"instructions", "timestamp":0
    }))
    .expect("valid system message");
    let user = serde_json::from_value(json!({
        "role":"user", "content":[{"type":"text","text":"read both"}], "timestamp":1
    }))
    .expect("valid user message");
    vec![
        system,
        user,
        assistant_message(
            json!([{"type":"text","text":"ok"}, call("a"), call("b")]),
            json!({"stopReason":"toolUse"}),
        ),
        result("a"),
        result("b"),
    ]
}

fn compare(messages: &[Message], borrowed: bool) {
    let normalize = |id: &str, _model: &Model, _source: &AssistantMessage| format!("new-{id}");
    let model = target_model();
    let actual = request::for_encoding(messages, &model, Some(&normalize));
    assert_eq!(matches!(actual, Cow::Borrowed(_)), borrowed);
    if borrowed {
        assert!(std::ptr::eq(actual.as_ref(), messages));
    }
    assert_matches_full_transform(messages, &model, &normalize, actual);
}

fn assert_matches_full_transform(
    messages: &[Message],
    model: &Model,
    normalize: &NormalizeToolCallIdFn,
    actual: Cow<'_, [Message]>,
) {
    let expected = transform_messages_with(messages, model, Some(normalize));
    let mut expected = to_values(expected);
    let mut actual = to_values(actual.into_owned());
    normalize_synthetic_timestamps(&mut expected);
    normalize_synthetic_timestamps(&mut actual);
    assert_eq!(
        kiana_json::js_object::stringify(&Value::Array(actual)),
        kiana_json::js_object::stringify(&Value::Array(expected))
    );
}

#[test]
fn same_model_paired_calls_borrow_the_input_without_copying_the_tool_arguments() {
    let mut messages = batch();
    messages.extend(batch());
    compare(&messages, true);
    let mut repeated = batch();
    repeated[2] = assistant_message(json!([call("a"), call("a")]), json!({}));
    repeated[4] = result("a");
    compare(&repeated, true);
    compare(&repeated[..4], false);
}

#[test]
fn switched_models_incomplete_calls_and_interleaved_instructions_use_full_transformation() {
    let mut messages = batch();
    messages.swap(3, 4);
    compare(&messages, false);
    messages.swap(3, 4);
    messages.insert(4, messages[0].clone());
    compare(&messages, false);
    messages.remove(4);
    for overrides in [
        json!({"provider":"other"}),
        json!({"api":"other"}),
        json!({"model":"other"}),
        json!({"stopReason":"aborted"}),
        json!({"stopReason":"error"}),
    ] {
        messages[2] = assistant_message(json!([call("a"), call("b")]), overrides);
        compare(&messages, false);
    }
    messages[2] = assistant_message(
        json!([{"type":"thinking","thinking":" "},call("a"),call("b")]),
        json!({}),
    );
    compare(&messages, false);
    compare(&messages[3..], false);
}

#[test]
fn failed_results_and_images_keep_the_existing_annotation_and_projection_rules() {
    let mut messages = batch();
    let Message::ToolResult(reply) = &mut messages[3] else {
        panic!("expected tool result")
    };
    reply.is_error = true;
    reply.content = serde_json::from_value(json!([{"type":"text","text":"Command aborted"}]))
        .expect("stop message");
    compare(&messages, false);

    let image = json!([{"type":"image","data":"YQ==","mimeType":"image/png"}]);
    let mut messages = batch();
    let Message::ToolResult(reply) = &mut messages[4] else {
        panic!("expected tool result")
    };
    reply.content = serde_json::from_value(image.clone()).expect("tool image");
    compare(&messages, false);
    let mut messages = batch();
    let Message::User(user) = &mut messages[1] else {
        panic!("expected user message")
    };
    user.content = serde_json::from_value(image).expect("user image");
    compare(&messages, false);
}

#[test]
fn provider_encoding_matches_the_reference_cases_even_with_cross_model_id_mapping() {
    let fixture = fixture();
    for case in fixture["cases"].as_array().expect("transform cases") {
        let model: Model = serde_json::from_value(case["model"].clone()).expect("model");
        let messages = messages_from(&case["messages"]);
        let normalize =
            |id: &str, _model: &Model, _source: &AssistantMessage| format!("mapped-{id}");
        let actual = request::for_encoding(&messages, &model, Some(&normalize));
        assert_matches_full_transform(&messages, &model, &normalize, actual);
    }
}
