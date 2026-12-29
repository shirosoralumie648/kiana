use crate::api_anthropic_codex as harness;
use harness::{MockHttpClient, MockResponse, context};
use kiana_ai::api::anthropic_messages::{AnthropicOptions, stream};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, Model, ModelInputModality, StopReason,
    TextContent, ToolCall, ToolResultMessage, UserContent, UserContentBlock, UserMessage,
};
use serde_json::Value;

fn model() -> Model {
    Model {
        id: "claude-test".into(),
        name: "test".into(),
        api: "anthropic-messages".into(),
        provider: "anthropic".into(),
        base_url: "http://127.0.0.1:9".into(),
        input: vec![ModelInputModality::Text],
        max_tokens: Some(1024),
        ..Default::default()
    }
}
fn assistant(ids: [&str; 2], same: bool) -> Message {
    Message::Assistant(AssistantMessage {
        content: ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                AssistantContentBlock::ToolCall(ToolCall {
                    id: (*id).into(),
                    name: "lookup".into(),
                    arguments: serde_json::json!({"stock": if i == 0 { "A" } else { "B" }})
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                    ..Default::default()
                })
            })
            .collect(),
        api: if same {
            "anthropic-messages"
        } else {
            "openai-completions"
        }
        .into(),
        provider: if same { "anthropic" } else { "other" }.into(),
        model: if same { "claude-test" } else { "other" }.into(),
        stop_reason: StopReason::ToolUse,
        ..Default::default()
    })
}
fn result(id: &str, value: &str, error: bool) -> Message {
    Message::ToolResult(ToolResultMessage {
        role: Default::default(),
        tool_call_id: id.into(),
        tool_name: "lookup".into(),
        content: vec![UserContentBlock::Text(TextContent {
            text: value.into(),
            ..Default::default()
        })],
        details: None,
        usage: None,
        nested_calls: None,
        is_error: error,
        timestamp: 0,
        duration_ms: None,
    })
}
fn user() -> Message {
    Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Text("check".into()),
        timestamp: 0,
    })
}
async fn request(messages: Vec<Message>) -> (Option<Value>, kiana_ai::types::AssistantMessage) {
    let fetch = MockHttpClient::fixed(MockResponse::sse(""));
    let mut base = harness::stream_options(fetch.clone());
    base.api_key = Some("test".into());
    let output = stream(
        &model(),
        &context(None, messages),
        AnthropicOptions {
            base,
            ..Default::default()
        },
    )
    .result()
    .await
    .expect("stream result");
    (fetch.first_json_body(), output)
}
#[tokio::test]
async fn collision_pairs_results_and_preserves_history() {
    let long_a = format!("{}A", "x".repeat(64));
    let long_b = format!("{}B", "x".repeat(64));
    for (a, b, reverse) in [
        ("alpha_1", "alpha_2", false),
        ("a.b", "a-c", false),
        ("a.b", "a_b", false),
        ("a.b", "a_b", true),
        (long_a.as_str(), long_b.as_str(), false),
    ] {
        let mut messages = vec![user(), assistant([a, b], false)];
        if reverse {
            messages.extend([result(b, "result-B", true), result(a, "result-A", false)]);
        } else {
            messages.extend([result(a, "result-A", false), result(b, "result-B", true)]);
        }
        let original = serde_json::to_value(&messages).unwrap();
        let (body, _) = request(messages.clone()).await;
        assert_eq!(serde_json::to_value(&messages).unwrap(), original);
        let body = body.unwrap();
        let calls = body["messages"][1]["content"].as_array().unwrap();
        let results = body["messages"][2]["content"].as_array().unwrap();
        let id_a = calls[0]["id"].as_str().unwrap();
        let id_b = calls[1]["id"].as_str().unwrap();
        assert_ne!(id_a, id_b);
        assert!(id_a.len() <= 64 && id_b.len() <= 64);
        assert!(
            id_a.bytes()
                .chain(id_b.bytes())
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        );
        assert_eq!(calls[0]["input"]["stock"], "A");
        assert_eq!(calls[1]["input"]["stock"], "B");
        if a == "a.b" && b == "a-c" {
            assert_eq!(id_a, "a_b");
            assert_eq!(id_b, "a-c");
        }
        if a == "alpha_1" {
            assert_eq!(id_a, a);
            assert_eq!(id_b, b);
        }
        if b == "a_b" {
            assert_eq!(id_b, b);
        }
        let (ra, rb) = if reverse {
            (&results[1], &results[0])
        } else {
            (&results[0], &results[1])
        };
        assert_eq!(ra["tool_use_id"], id_a);
        assert_eq!(rb["tool_use_id"], id_b);
        assert_eq!(ra["content"], "result-A");
        assert_eq!(rb["content"], "result-B");
        assert_eq!(ra["is_error"], false);
        assert_eq!(rb["is_error"], true);
        let (again, _) = request(messages).await;
        assert_eq!(body, again.unwrap());
    }
}
#[tokio::test]
async fn reused_ids_are_scoped_to_each_turn_and_same_model() {
    let messages = vec![
        user(),
        assistant(["a.b", "a_b"], false),
        result("a.b", "one", false),
        result("a_b", "two", false),
        assistant(["a.b", "z"], false),
        result("a.b", "three", false),
        result("z", "four", false),
        assistant(["a_b", "z"], true),
        result("a_b", "five", false),
        result("z", "six", false),
    ];
    let (body, _) = request(messages).await;
    let body = body.unwrap();
    assert_eq!(body["messages"][3]["content"][0]["id"], "a_b");
    assert_eq!(body["messages"][4]["content"][0]["tool_use_id"], "a_b");
    assert_eq!(body["messages"][5]["content"][0]["id"], "a_b");
    assert_eq!(body["messages"][6]["content"][0]["tool_use_id"], "a_b");
}
#[tokio::test]
async fn duplicate_source_id_reports_ambiguous_turn_without_request() {
    let (body, output) = request(vec![
        user(),
        assistant(["dup", "dup"], false),
        result("dup", "one", false),
        result("dup", "two", false),
    ])
    .await;
    assert!(body.is_none());
    assert!(output.error_message.unwrap().contains("assistant turn 1"));
}
