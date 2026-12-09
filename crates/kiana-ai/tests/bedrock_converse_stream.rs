use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as PollContext, Poll};
use std::time::Duration;

use futures_core::Stream;
use kiana_ai::api::bedrock_converse_stream::{BedrockOptions, stream};
use kiana_ai::http::{BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse};
use kiana_ai::types::{
    AssistantMessageEvent, Context, DoneReason, Message, Model, ProviderResponse, StreamOptions,
    UserContent, UserMessage, UserRole,
};
use kiana_ai::utils::transcript::normalize_context;
use tokio_util::sync::{CancellationToken, DropGuard};

#[tokio::test]
async fn finishes_before_dropping_the_response_body() {
    let model = Model {
        id: "us.anthropic.claude-opus-4-8".into(),
        api: "bedrock-converse-stream".into(),
        provider: "amazon-bedrock".into(),
        base_url: "https://bedrock-runtime.us-east-1.amazonaws.com".into(),
        ..Model::default()
    };
    let context = normalize_context(&Context {
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("hello".into()),
            timestamp: 1,
        })],
        ..Context::default()
    });
    let signal = CancellationToken::new();
    let events = stream(
        &model,
        &context,
        BedrockOptions {
            region: Some("us-east-1".into()),
            base: StreamOptions {
                env: Some(
                    [("AWS_BEDROCK_SKIP_AUTH", "1"), ("AWS_MAX_ATTEMPTS", "1")]
                        .into_iter()
                        .map(|(name, value)| (name.into(), value.into()))
                        .collect(),
                ),
                fetch: Some(Arc::new(CancelOnDropClient)),
                signal: Some(signal.clone()),
                ..StreamOptions::default()
            },
            ..BedrockOptions::default()
        },
    );

    let terminal = tokio::time::timeout(Duration::from_secs(10), async {
        let start = events.recv().await;
        assert!(
            matches!(start, Some(AssistantMessageEvent::Start { .. })),
            "{start:?}"
        );
        let terminal = events.recv().await;
        // The injected body cancels the request signal only when it is dropped.
        signal.cancelled().await;
        terminal
    })
    .await
    .expect("Bedrock must emit a terminal event and release the response body");
    assert!(
        matches!(
            terminal,
            Some(AssistantMessageEvent::Done {
                reason: DoneReason::Stop,
                ..
            })
        ),
        "expected normal completion, got {terminal:?}"
    );
}

struct CancelOnDropClient;

impl HttpClient for CancelOnDropClient {
    fn execute<'a>(
        &'a self,
        _request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            let mut chunk = event_frame("messageStart", br#"{"role":"assistant"}"#);
            chunk.extend(event_frame("messageStop", br#"{"stopReason":"end_turn"}"#));
            Ok(HttpResponse {
                response: ProviderResponse {
                    status: 200,
                    headers: Default::default(),
                },
                body: Box::pin(CancelOnDropBody {
                    chunk: Some(chunk),
                    _cancel_on_drop: signal.expect("request signal").clone().drop_guard(),
                }),
            })
        })
    }
}

struct CancelOnDropBody {
    chunk: Option<Vec<u8>>,
    _cancel_on_drop: DropGuard,
}

impl Stream for CancelOnDropBody {
    type Item = Result<Vec<u8>, HttpError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut PollContext<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.chunk.take().map(Ok))
    }
}

fn event_frame(event_type: &str, payload: &[u8]) -> Vec<u8> {
    let mut headers = Vec::new();
    for (name, value) in [
        (":message-type", "event"),
        (":event-type", event_type),
        (":content-type", "application/json"),
    ] {
        headers.push(name.len() as u8);
        headers.extend_from_slice(name.as_bytes());
        headers.push(7); // string
        headers.extend_from_slice(&(value.len() as u16).to_be_bytes());
        headers.extend_from_slice(value.as_bytes());
    }
    let total = 12 + headers.len() + payload.len() + 4;
    let mut frame = Vec::with_capacity(total);
    frame.extend_from_slice(&(total as u32).to_be_bytes());
    frame.extend_from_slice(&(headers.len() as u32).to_be_bytes());
    frame.extend_from_slice(&crc32fast::hash(&frame).to_be_bytes());
    frame.extend_from_slice(&headers);
    frame.extend_from_slice(payload);
    frame.extend_from_slice(&crc32fast::hash(&frame).to_be_bytes());
    frame
}
