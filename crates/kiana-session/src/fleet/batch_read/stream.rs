//! Observe the final supported provider payload for a restricted read.

use kiana_agent_core::types::StreamFn;
use std::sync::Arc;

pub(crate) fn batch_evidence_stream(
    inner: StreamFn,
    evidence: Arc<crate::fleet::batch_read::ReadEvidence>,
    task: String,
    models: Option<kiana_config::models::runtime::ModelRuntime>,
) -> StreamFn {
    Arc::new(move |model, context, options| {
        let messages = context
            .as_context()
            .messages
            .iter()
            .filter_map(|message| match message {
                kiana_ai::types::Message::ToolResult(result) => Some(result.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let users = context
            .as_context()
            .messages
            .iter()
            .filter_map(|message| match message {
                kiana_ai::types::Message::User(user) => Some(user),
                _ => None,
            })
            .collect::<Vec<_>>();
        let task_matched = match users.as_slice() {
            [user] => match &user.content {
                kiana_ai::types::UserContent::Text(text) => text == &task,
                kiana_ai::types::UserContent::Blocks(blocks) => {
                    matches!(blocks.as_slice(), [kiana_ai::types::UserContentBlock::Text(text)] if text.text == task)
                }
            },
            _ => false,
        };
        let mut options = options;
        let epoch = models
            .as_ref()
            .and_then(|models| models.builtin_provider_epoch("openai"));
        let mut observing = false;
        if model.api == "openai-responses"
            && model.provider == "openai"
            && model.base_url.trim_end_matches('/') == "https://api.openai.com/v1"
            && epoch.is_some()
        {
            let options = options.get_or_insert_with(Default::default);
            if permits_host_observer(&options.base) {
                let observed = evidence.clone();
                let expected_task = task.clone();
                let models = models.clone().expect("epoch requires model runtime");
                let expected_epoch = epoch.expect("checked epoch");
                options.base.on_payload = Some(Arc::new(move |payload, actual_model| {
                    let verified = actual_model.api == "openai-responses"
                        && actual_model.provider == "openai"
                        && actual_model.base_url.trim_end_matches('/')
                            == "https://api.openai.com/v1"
                        && models.builtin_provider_epoch("openai") == Some(expected_epoch);
                    observed.host_adapter(verified);
                    if verified {
                        observed.openai_payload(&payload, &expected_task);
                    }
                    None
                }));
                observing = true;
            }
        }
        if !observing {
            evidence.host_adapter(false);
        }
        let future = inner(model, context, options);
        let evidence = evidence.clone();
        Box::pin(async move {
            let result = future.await;
            if result.is_ok() {
                evidence.sent_task(task_matched);
                for item in messages {
                    evidence.sent_result(
                        &item.tool_call_id,
                        &item.tool_name,
                        &item.content,
                        item.is_error,
                    );
                }
            }
            result
        })
    })
}

fn permits_host_observer(options: &kiana_ai::types::StreamOptions) -> bool {
    options.on_payload.is_none()
        && options.on_payload_async.is_none()
        && options.fetch.is_none()
        && options.upstream_gateway.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::{
        Context, Message, Model, TextContent, ToolResultMessage, TranscriptContext, UserContent,
        UserContentBlock, UserMessage,
    };

    #[tokio::test(flavor = "current_thread")]
    async fn injected_stream_cannot_attest_a_payload() {
        let evidence = Arc::new(crate::fleet::batch_read::ReadEvidence::new("/a.txt".into()));
        let content = vec![UserContentBlock::Text(TextContent {
            text: "B".into(),
            ..Default::default()
        })];
        evidence.source_bytes("one", std::path::Path::new("/a.txt"), b"B");
        evidence.tool_output("one", content.clone(), false);
        let context = TranscriptContext::from_normalized(Context {
            messages: vec![
                Message::User(UserMessage {
                    role: Default::default(),
                    content: UserContent::Text("task".into()),
                    timestamp: 1,
                }),
                Message::ToolResult(ToolResultMessage {
                    role: Default::default(),
                    tool_call_id: "one".into(),
                    tool_name: "read".into(),
                    content,
                    details: None,
                    usage: None,
                    nested_calls: None,
                    is_error: false,
                    timestamp: 2,
                    duration_ms: None,
                }),
            ],
            ..Default::default()
        });
        let inner: StreamFn = Arc::new(|_, _, options| {
            assert!(
                options
                    .as_ref()
                    .is_none_or(|options| options.base.on_payload.is_none())
            );
            Box::pin(async { Ok(kiana_ai::event_stream::AssistantMessageEventStream::new()) })
        });
        let stream = batch_evidence_stream(inner, evidence.clone(), "task".into(), None);
        let model = Model {
            api: "openai-responses".into(),
            provider: "openai".into(),
            base_url: "https://api.openai.com/v1".into(),
            ..Default::default()
        };
        stream(model, context, None).await.unwrap();
        assert_eq!(evidence.version(), None);
    }
    struct UnusedClient;
    impl kiana_ai::http::HttpClient for UnusedClient {
        fn execute<'a>(
            &'a self,
            _: kiana_ai::http::HttpRequest,
            _: Option<&'a tokio_util::sync::CancellationToken>,
        ) -> kiana_ai::http::BoxFuture<
            'a,
            Result<kiana_ai::http::HttpResponse, kiana_ai::http::HttpError>,
        > {
            Box::pin(async { Err(kiana_ai::http::HttpError::new("not called")) })
        }
    }

    #[test]
    fn existing_payload_callback_or_custom_transport_cannot_attest() {
        let mut options = kiana_ai::types::StreamOptions::default();
        assert!(permits_host_observer(&options));
        options.on_payload = Some(Arc::new(|payload, _| Some(payload)));
        assert!(!permits_host_observer(&options));
        options.on_payload = None;
        options.fetch = Some(Arc::new(UnusedClient));
        assert!(!permits_host_observer(&options));
    }
}
