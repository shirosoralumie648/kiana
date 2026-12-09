use kiana_ai::api::{anthropic_messages, google_generative_ai};
use kiana_ai::types::{
    Context, Message, Model, SimpleStreamOptions, StreamOptions, ThinkingLevel, UserContent,
    UserMessage, UserRole,
};
use kiana_ai::utils::transcript::normalize_context;
use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn forwards_model_body_extensions_to_anthropic_and_gemini() {
    let context = normalize_context(&Context {
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("Hello".into()),
            timestamp: 1,
        })],
        ..Context::default()
    });
    for api in ["anthropic-messages", "google-generative-ai"] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": {"message": "request recorded"}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let model = Model {
            id: "gateway-model".into(),
            name: "Gateway Model".into(),
            api: api.into(),
            provider: "local-test".into(),
            base_url: server.uri(),
            reasoning: Some(true),
            context_window: Some(200_000),
            max_tokens: Some(128_000),
            sampling_params: Some(
                [
                    ("providerExtension".into(), json!({"enabled": true})),
                    ("providerMode".into(), json!("model default")),
                ]
                .into_iter()
                .collect(),
            ),
            ..Model::default()
        };
        let options = SimpleStreamOptions {
            reasoning: Some(ThinkingLevel::Max),
            base: StreamOptions {
                api_key: Some("test-key".into()),
                sampling_params: Some(
                    [("providerMode".into(), json!("request override"))]
                        .into_iter()
                        .collect(),
                ),
                ..StreamOptions::default()
            },
            ..SimpleStreamOptions::default()
        };
        let stream = match api {
            "anthropic-messages" => anthropic_messages::stream_simple(&model, &context, options),
            _ => google_generative_ai::stream_simple(&model, &context, options),
        }
        .expect("stream");
        let _ = stream.result().await;
        let requests = server.received_requests().await.expect("recorded requests");
        assert_eq!(requests.len(), 1, "{api}");
        let body: Value = requests[0].body_json().expect("request JSON");
        assert_eq!(body["providerExtension"], json!({"enabled": true}), "{api}");
        assert_eq!(body["providerMode"], "request override", "{api}");
        assert!(body.get("httpOptions").is_none(), "{api}");
        let thinking_budget = match api {
            "anthropic-messages" => &body["thinking"]["budget_tokens"],
            _ => &body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        };
        assert_eq!(thinking_budget, 65_536, "{api}");
    }
}
