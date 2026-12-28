//! 假模型：按脚本回话、断流、限流。
//!
//! 两层：
//!
//! - 薄封装 [`kiana_ai::providers::faux`]：[`reply`]、[`disconnect`]、[`rate_limit`] 是
//!   [`FauxResponseStep`]，塞进 `FauxCore::set_responses` 即可。faux 不经过 HTTP 层：
//!   [`disconnect`] 在请求阶段立即报错（不会先出 delta），[`rate_limit`] 只是 429 文本
//!   （不设 status/headers，`get_retry_delay_ms` 读不到 `Retry-After`）。
//! - [`ScriptedProvider`]：本地脚本化的 HTTP/SSE 假 provider（[`ScriptedResponse`]），
//!   走真实的 `openai-completions` 适配器与 `provider_retry` 重试路径。它既是
//!   `HttpClient` 也是 `ProviderStreams`：`stream`/`stream_simple` 把 `options.fetch`
//!   指回自己。[`ScriptedResponse::rate_limit`] 回 429 + 可选 `Retry-After` 头，
//!   [`ScriptedResponse::disconnect`] 先出一段 delta 再断流。
//!
//! 需要这个 feature 的 crate 在 dev-dependencies 里写
//! `kiana-test-support = { workspace = true, features = ["model"] }`。
//! 本模块的单测也带 `feature = "model"`：`cargo test -p kiana-test-support --features model` 才跑。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use kiana_ai::http::{BoxFuture, ByteStream, HttpClient, HttpError, HttpRequest, HttpResponse};
use kiana_ai::models::ProviderStreams;
use kiana_ai::types::{
    Model, ProviderResponse, SimpleStreamOptions, StreamOptions, TranscriptContext,
};
use kiana_ai::utils::diagnostics::ThrownValue;

pub use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxCore, FauxModelDefinition, FauxProviderState,
    FauxResponseInput, FauxResponseStep, RegisterFauxProviderOptions, create_faux_core,
    faux_assistant_message, faux_provider, faux_provider_with, faux_text,
};

/// 回一句纯文本。
pub fn reply(text: impl Into<String>) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        text.into(),
        FauxAssistantMessageOptions::default(),
    ))
}

/// 请求阶段立即报错：工厂返回错误，流以 `stopReason = "error"` 结束（不先出 delta）。
pub fn disconnect(message: impl Into<String>) -> FauxResponseStep {
    let message = message.into();
    FauxResponseStep::factory(move |_input| {
        let message = message.clone();
        async move { Err(ThrownValue::from_text(message)) }
    })
}

/// 429 错误文本（可选 `Retry-After: <秒>`）。只写文本，不设 status/headers。
fn rate_limit_message(retry_after_secs: Option<u64>) -> String {
    match retry_after_secs {
        Some(secs) => format!("429 Too Many Requests\nRetry-After: {secs}"),
        None => "429 Too Many Requests".to_string(),
    }
}

/// 限流：`429 Too Many Requests` 错误文本，可选 `Retry-After: <秒>`。
///
/// 和 [`disconnect`] 一样是请求阶段报错。`Retry-After` 只在文本里，不是
/// `ProviderError` 头，`get_retry_delay_ms` 不会读它；要真走重试路径用
/// [`ScriptedResponse::rate_limit`]。
pub fn rate_limit(retry_after_secs: Option<u64>) -> FauxResponseStep {
    disconnect(rate_limit_message(retry_after_secs))
}

/// 一条脚本化 HTTP 响应：状态码、响应头和按到达顺序的字节块。
#[derive(Clone)]
pub struct ScriptedResponse {
    status: u16,
    headers: Vec<(String, String)>,
    chunks: Vec<Result<Vec<u8>, String>>,
}

impl ScriptedResponse {
    /// 200 的 SSE 回复：`content` delta → `finish_reason: "stop"` → `[DONE]`。
    pub fn reply(text: impl Into<String>) -> Self {
        let escaped = json_escape(&text.into());
        let delta = format!(
            "data: {{\"id\":\"chatcmpl-scripted\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{escaped}\"}}}}]}}\n\n"
        );
        let finish = "data: {\"id\":\"chatcmpl-scripted\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
        Self {
            status: 200,
            headers: sse_headers(),
            chunks: vec![
                Ok(delta.into_bytes()),
                Ok(finish.as_bytes().to_vec()),
                Ok(b"data: [DONE]\n\n".to_vec()),
            ],
        }
    }

    /// 429 + `{"error":{"message":"rate limited"}}`；`Some(秒)` 时加 `retry-after` 头。
    pub fn rate_limit(retry_after_secs: Option<u64>) -> Self {
        let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
        if let Some(secs) = retry_after_secs {
            headers.push(("retry-after".to_string(), secs.to_string()));
        }
        Self {
            status: 429,
            headers,
            chunks: vec![Ok(b"{\"error\":{\"message\":\"rate limited\"}}".to_vec())],
        }
    }

    /// 200 的 SSE 流：先出一个 `content` delta，然后 body 流报错（中途断流）。
    pub fn disconnect(message: impl Into<String>) -> Self {
        Self {
            status: 200,
            headers: sse_headers(),
            chunks: vec![
                Ok(b"data: {\"id\":\"chatcmpl-scripted\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"part\"}}]}\n\n".to_vec()),
                Err(message.into()),
            ],
        }
    }
}

fn sse_headers() -> Vec<(String, String)> {
    vec![("content-type".to_string(), "text/event-stream".to_string())]
}

/// 脚本化的本地 HTTP/SSE 假 provider：既是 [`HttpClient`] 也是 [`ProviderStreams`]。
#[derive(Clone)]
pub struct ScriptedProvider {
    requests: Arc<Mutex<Vec<HttpRequest>>>,
    responses: Arc<Mutex<VecDeque<ScriptedResponse>>>,
}

impl ScriptedProvider {
    /// 按顺序消费这些响应；队列空了 `execute` 会 panic。
    pub fn new(responses: Vec<ScriptedResponse>) -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            responses: Arc::new(Mutex::new(responses.into())),
        }
    }

    /// 已收到的请求数（含重试）。
    pub fn request_count(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// 配套的模型定义：`api = "openai-completions"`，`base_url` 是合法 URL。
    pub fn model(&self) -> Model {
        Model {
            id: "scripted-model".into(),
            name: "Scripted Model".into(),
            api: "openai-completions".into(),
            provider: "scripted".into(),
            base_url: "https://scripted.invalid/v1".into(),
            reasoning: Some(false),
            context_window: Some(1000),
            max_tokens: Some(100),
            ..Model::default()
        }
    }
}

impl HttpClient for ScriptedProvider {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            self.requests
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(request);
            let scripted = self
                .responses
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front()
                .expect("ScriptedProvider 的响应队列空了");
            let body: ByteStream = Box::pin(ScriptedBody {
                chunks: scripted
                    .chunks
                    .into_iter()
                    .map(|chunk| chunk.map_err(HttpError::new))
                    .collect(),
            });
            Ok(HttpResponse {
                response: ProviderResponse {
                    status: scripted.status,
                    headers: scripted.headers.into_iter().collect(),
                },
                body,
            })
        })
    }
}

struct ScriptedBody {
    chunks: VecDeque<Result<Vec<u8>, HttpError>>,
}

impl futures_core::Stream for ScriptedBody {
    type Item = Result<Vec<u8>, HttpError>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::task::Poll::Ready(self.chunks.pop_front())
    }
}

impl ProviderStreams for ScriptedProvider {
    fn stream(
        &self,
        model: &Model,
        context: &TranscriptContext,
        options: StreamOptions,
    ) -> kiana_ai::event_stream::AssistantMessageEventStream {
        let mut options = options;
        if options.fetch.is_none() {
            options.fetch = Some(Arc::new(self.clone()));
        }
        kiana_ai::api::openai_completions::stream(model, context, options)
    }

    fn stream_simple(
        &self,
        model: &Model,
        context: &TranscriptContext,
        options: SimpleStreamOptions,
    ) -> kiana_ai::event_stream::AssistantMessageEventStream {
        let mut options = options;
        if options.base.fetch.is_none() {
            options.base.fetch = Some(Arc::new(self.clone()));
        }
        match kiana_ai::api::openai_completions::stream_simple(model, context, options) {
            Ok(stream) => stream,
            Err(error) => kiana_ai::api::lazy::lazy_stream_error(model, error),
        }
    }
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(all(test, feature = "model"))]
mod tests {
    use super::*;
    use kiana_ai::types::{
        AssistantContentBlock, Context, Message, StopReason, UserContent, UserMessage, UserRole,
    };

    fn context(text: &str) -> TranscriptContext {
        kiana_ai::utils::transcript::normalize_context(&Context {
            messages: vec![Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(text.to_string()),
                timestamp: 1_700_000_000_000,
            })],
            ..Context::default()
        })
    }

    fn options(max_retries: u32) -> SimpleStreamOptions {
        SimpleStreamOptions {
            base: StreamOptions {
                api_key: Some("test".into()),
                max_retries: Some(max_retries),
                ..StreamOptions::default()
            },
            ..SimpleStreamOptions::default()
        }
    }

    #[test]
    fn reply_is_a_message_step() {
        assert!(matches!(reply("hi"), FauxResponseStep::Message(_)));
    }

    #[test]
    fn disconnect_is_a_factory_step() {
        assert!(matches!(disconnect("boom"), FauxResponseStep::Factory(_)));
    }

    #[test]
    fn rate_limit_is_a_factory_step_with_retry_after_text() {
        assert!(matches!(rate_limit(Some(1)), FauxResponseStep::Factory(_)));
        assert_eq!(
            rate_limit_message(Some(2)),
            "429 Too Many Requests\nRetry-After: 2"
        );
        assert_eq!(rate_limit_message(None), "429 Too Many Requests");
    }

    #[tokio::test]
    async fn scripted_reply_returns_the_text() {
        let provider = ScriptedProvider::new(vec![ScriptedResponse::reply("你好")]);
        let message = provider
            .stream_simple(&provider.model(), &context("hi"), options(0))
            .result()
            .await
            .expect("stream result");
        assert_eq!(message.stop_reason, StopReason::Stop);
        assert_eq!(provider.request_count(), 1);
        match &message.content[0] {
            AssistantContentBlock::Text(text) => assert_eq!(text.text, "你好"),
            other => panic!("unexpected content block: {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn scripted_rate_limit_goes_through_the_retry_path() {
        let provider = ScriptedProvider::new(vec![
            ScriptedResponse::rate_limit(Some(2)),
            ScriptedResponse::reply("你好"),
        ]);
        let started = tokio::time::Instant::now();
        let message = provider
            .stream_simple(&provider.model(), &context("hi"), options(1))
            .result()
            .await
            .expect("stream result");
        assert_eq!(message.stop_reason, StopReason::Stop);
        assert_eq!(provider.request_count(), 2);
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(2));
    }

    #[tokio::test]
    async fn scripted_disconnect_ends_the_stream_with_an_error() {
        let provider = ScriptedProvider::new(vec![ScriptedResponse::disconnect("断流了")]);
        let message = provider
            .stream_simple(&provider.model(), &context("hi"), options(0))
            .result()
            .await
            .expect("stream result");
        assert_eq!(message.stop_reason, StopReason::Error);
        assert!(message.error_message.unwrap_or_default().contains("断流了"));
    }
}
