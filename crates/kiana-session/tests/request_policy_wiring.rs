//! 第 9 周：请求策略在发网络前执行（能力门/预检）。
//!
//! 前半部分直接调用内建 `stream_simple_stream_fn`；最后一个测试走完整
//! `AgentSession` + **自定义 stream_fn**（SDK/嵌入路径），验证
//! `standard_stream_function` 没有绕过 `apply_session_request_policy`。

use crate::common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{HarnessOptions, create_harness, run};
use kiana_agent_core::types::BoxFuture;
use kiana_ai::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use kiana_ai::types::{
    Context, ImageContent, ImageKind, Message, Model, ModelInputModality, SimpleStreamOptions,
    UserContent, UserContentBlock, UserMessage, UserRole,
};
use kiana_ai::utils::transcript::normalize_context;
use kiana_session::agent_session::stream_simple_stream_fn;
use tokio_util::sync::CancellationToken;

/// 计数 mock client：任何真实网络尝试都会让断言失败。
struct CountingClient {
    calls: Arc<AtomicUsize>,
}

impl HttpClient for CountingClient {
    fn execute<'a>(
        &'a self,
        _request: HttpRequest,
        _signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(HttpError::new("network must not be reached")) })
    }
}

fn text_model() -> Model {
    Model {
        id: "claude-test".to_string(),
        provider: "anthropic".to_string(),
        api: "anthropic-messages".to_string(),
        base_url: "http://127.0.0.1:9".to_string(),
        input: vec![ModelInputModality::Text],
        context_window: Some(200_000),
        max_tokens: Some(1_024),
        ..Model::default()
    }
}

fn user_message(content: UserContent) -> Message {
    Message::User(UserMessage {
        role: UserRole::User,
        content,
        timestamp: 0,
    })
}

fn normalized(messages: Vec<Message>) -> kiana_ai::types::TranscriptContext {
    normalize_context(&Context {
        system_prompt: Some("system".to_string()),
        messages,
        tools: None,
    })
}

/// 文本模型收到图片：能力门在 HTTP 前返回 `Unsupported`，请求数为 0。
#[tokio::test]
async fn unsupported_vision_fails_before_any_http_request() {
    let calls = Arc::new(AtomicUsize::new(0));
    let context = normalized(vec![user_message(UserContent::Blocks(vec![
        UserContentBlock::Image(ImageContent {
            kind_image: ImageKind::Image,
            data: "AAAA".to_string(),
            mime_type: "image/png".to_string(),
        }),
    ]))]);
    let mut options = SimpleStreamOptions::default();
    options.base.fetch = Some(Arc::new(CountingClient {
        calls: Arc::clone(&calls),
    }));
    options.base.api_key = Some("fake".to_string());
    let error = match stream_simple_stream_fn()(text_model(), context, Some(options)).await {
        Ok(_) => panic!("vision must be rejected before dispatch"),
        Err(error) => error,
    };
    assert_eq!(error.kind, kiana_ai::AiErrorKind::Unsupported, "{error:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// 超窗上下文：预检在 HTTP 前返回 typed `ContextWindowExceeded`，请求数为 0。
#[tokio::test]
async fn context_window_precheck_fails_before_any_http_request() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut model = text_model();
    model.context_window = Some(100);
    let context = normalized(vec![user_message(UserContent::Text("x".repeat(4_000)))]);
    let mut options = SimpleStreamOptions::default();
    options.base.fetch = Some(Arc::new(CountingClient {
        calls: Arc::clone(&calls),
    }));
    options.base.api_key = Some("fake".to_string());
    let error = match stream_simple_stream_fn()(model, context, Some(options)).await {
        Ok(_) => panic!("oversized input must be rejected before dispatch"),
        Err(error) => error,
    };
    assert_eq!(error.name, "ContextWindowExceeded", "{error:?}");
    assert!(
        error.detail.is_some(),
        "typed error must carry ContextWindowExceeded detail"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// SDK/嵌入路径：宿主传入自定义 `stream_fn` 时，`AgentSession` 的 wrapper 仍必须应用
/// 请求策略。策略会把输出预算写回 `options.base.max_tokens`；没有 wrapper 时自定义
/// stream_fn 看到的是原始（未规划）选项。
#[tokio::test]
async fn session_wrapper_applies_policy_to_custom_stream_fn() {
    use kiana_agent_core::types::StreamFn;
    use kiana_ai::event_stream::{
        AssistantMessageEventStream, create_assistant_message_event_stream,
    };
    use kiana_ai::providers::faux::{FauxAssistantMessageOptions, faux_assistant_message};
    use kiana_ai::types::{AssistantMessageEvent, DoneReason};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn message_stream(text: &str) -> AssistantMessageEventStream {
        let message = faux_assistant_message(text, FauxAssistantMessageOptions::default());
        let stream = create_assistant_message_event_stream();
        let _ = stream.push(AssistantMessageEvent::Done {
            reason: DoneReason::Stop,
            message: Box::new(message.clone()),
        });
        stream.end(message);
        stream
    }

    run(async {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen_max_tokens: Arc<Mutex<Option<Option<u64>>>> = Arc::new(Mutex::new(None));
        let calls_for_stream = Arc::clone(&calls);
        let max_tokens_for_stream = Arc::clone(&seen_max_tokens);
        let custom_stream: StreamFn = Arc::new(move |_model, _context, options| {
            calls_for_stream.fetch_add(1, Ordering::SeqCst);
            *max_tokens_for_stream
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some(options.and_then(|options| options.base.max_tokens));
            Box::pin(async move { Ok(message_stream("ok")) })
        });

        let harness = create_harness(HarnessOptions {
            provider: Some("mock".to_string()),
            models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
                id: "budget-model".to_string(),
                max_tokens: Some(777),
                ..Default::default()
            }]),
            stream_fn: Some(custom_stream),
            ..Default::default()
        })
        .await;

        harness
            .session
            .prompt("hello".to_string(), Default::default())
            .await
            .expect("prompt");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "custom stream must be called once"
        );
        let seen = *seen_max_tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(
            seen,
            Some(Some(777)),
            "the wrapper must run the request policy and write the planned output budget"
        );
        harness.cleanup();
    })
    .await;
}
