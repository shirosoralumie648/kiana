#![allow(clippy::result_large_err)]
//! api/google-generative-ai.ts——Gemini（Google AI Studio / Generative Language API）。
//!
//! Rust 侧不用 `@google/genai` SDK：客户端构造参数由
//! [`crate::api::google_shared::GoogleClientConfig`] 承载，请求走
//! `POST {base}/{version}/models/{model}:streamGenerateContent?alt=sse`。
//!
//! # 这个文件负责什么
//!
//! 把 `Model` + `TranscriptContext` + [`GoogleOptions`] 编排成一次 Gemini 流式请求：
//! 预检、构造请求体、发请求、消费 SSE、判定终态。消息/工具转换、思考配置、URL 拼接、
//! 鉴权头与 SSE 解码都在 [`crate::api::google_shared`]；本文件不重复这些逻辑。
//!
//! # 调用方
//!
//! `providers::google::google_provider` 使用
//! [`google_generative_ai_api`]；`compat` 的旧全局入口也按注册表分派到这里。
//!
//! # 一次 `stream` 的执行顺序
//!
//! 1. [`stream`] 同步返回 [`AssistantMessageEventStream`]；真正的请求在 `spawn_forward`
//!    里执行（有 tokio runtime 时 `spawn`，否则专用线程 + current-thread runtime）。
//! 2. 预检：拒绝自定义 `fetch`，要求非空 `api_key`，按 model 构造客户端配置。
//! 3. `collapse_system_messages` 归一化上下文 → `build_params` 生成请求体；
//!    `on_payload` 返回 `Some` 时整体替换请求体。
//! 4. `request_stream` 发请求（重试只覆盖“等到响应头”阶段）；成功后才推 `start`。
//! 5. `read_google_events` 读 SSE：每个 chunk 先回调 `on_provider_stream_event`，再交给
//!    `handle_google_chunk` 更新 output 并推 text/thinking/toolCall 增量事件。
//! 6. 结束后补发未关闭块的 end 事件，检查取消 / 缺 finishReason / aborted-error，
//!    推 `done` 并结束流。
//!
//! 任一步失败都落在 [`stream`] 的错误分支：按取消令牌是否已触发选择 `Aborted` 或
//! `Error`，把当前 output 包进 `error` 事件后结束流。
//!
//! # 与 TS 的差异
//!
//! - TS 用 `try/catch` 包住整个异步体；Rust 用 `run_stream` 的 `Result` + 外层统一
//!   生成错误事件，错误文案与 TS 相同。
//! - TS 允许显式传 `globalThis.fetch`（与默认实现同一对象时放行）；Rust 的 `fetch`
//!   是 `Option<Arc<dyn HttpClient>>`，直连时拒绝外部注入。账号提供方可在注册时固定传输。
//! - `stream_simple` 的“缺 API key 同步抛错”在 Rust 用 `Result<_, AiError>` 表达；
//!   [`google_generative_ai_api`] 再把它映射成流上的 error 事件。
//!
//! # 失败模式
//!
//! - 缺 key：`stream` 产生 error 事件；`stream_simple` 直接返回 `Err`。
//! - 非 2xx：`request_stream` 把响应按 SDK 的 `ApiError` 形状转成 `GoogleFailure`。
//!   只有 4xx/5xx（400–599）的响应才带 `status`（`google_shared::throw_error_if_not_ok`
//!   只在 400 <= status < 600 时调用 `with_status`）；其余非 2xx（如 1xx/3xx 中的 304）
//!   与 JSON 解析失败不带 `status`，因此不会重试。带 status 且属于 408/409/429/5xx 的
//!   错误才进入重试判断，而 `max_retries` 默认是 0（实际仍不重试）。
//! - 流内 `error.code`、非法 JSON、残缺 SSE：`read_google_events` 返回 `GoogleFailure`。
//! - 流读完仍没有 finishReason：`"Google stream ended without a finish reason"`。

use std::sync::Arc;

use serde_json::Value;

use crate::api::google_shared::{
    GoogleFailure, GoogleParamsOptions, GoogleStreamState, GoogleThinkingOption, build_params,
    build_simple_google_thinking, create_gemini_client, finish_google_block, handle_google_chunk,
    read_google_events, request_stream_with_retry_hint,
};
use crate::api::lazy::{lazy_stream_error, spawn_forward};
use crate::api::simple_options::build_base_options;
use crate::error::{AiError, AiErrorKind};
use crate::event_stream::AssistantMessageEventStream;
use crate::http::HttpClient;
use crate::models::ProviderStreams;
use crate::types::{
    AssistantMessage, AssistantMessageEvent, AssistantRole, ErrorReason, Model,
    SimpleStreamOptions, StopReason, StreamOptions, TranscriptContext, Usage,
};
use crate::utils::transcript::collapse_system_messages;

/// `GoogleOptions`。
#[derive(Default)]
pub struct GoogleOptions {
    /// 通用的流选项：鉴权、provider env、头、取消、回调、重试与超时。
    pub base: StreamOptions,
    /// `"auto" | "none" | "any"`。
    ///
    /// 原样交给 `google_shared::resolve_google_function_calling_mode`：`none`/`any`
    /// 优先于 strict 模式；没有 strict 工具时，其它非空字符串由 `map_tool_choice`
    /// 回退成 `AUTO`。
    pub tool_choice: Option<String>,
    /// 思考配置；`None` 表示完全不发 `thinkingConfig`（与 `enabled: false` 不同，
    /// 后者在支持思考的模型上会发“关闭思考”的配置）。
    pub thinking: Option<GoogleThinkingOption>,
}

fn missing_api_key_message(model: &Model) -> String {
    if model.provider == "google" {
        "Missing Google Gemini API key. Set GEMINI_API_KEY or GOOGLE_API_KEY in your environment and retry.".into()
    } else {
        format!("No API key for provider: {}", model.provider)
    }
}

fn request_api_key<'a>(
    model: &Model,
    options: &'a StreamOptions,
) -> Result<Option<&'a str>, String> {
    if options.upstream_gateway.is_some() {
        return Ok(None);
    }
    options
        .api_key
        .as_deref()
        .filter(|key| !key.is_empty())
        .map(Some)
        .ok_or_else(|| missing_api_key_message(model))
}

/// `stream(model, context, options)`。
///
/// 同步返回事件流：请求、SSE 解析与事件推送都在后台任务里执行。
///
/// # 输入
///
/// - `model`、`context`：函数先克隆两者，调用方可在返回后继续复用；
/// - `options`：通用 [`StreamOptions`] 加上 Gemini 专属的 `tool_choice`/`thinking`。
///   直连模式需要 API key，且不支持自定义 fetch。网关模式使用各端点的凭据。
///
/// # 输出与副作用
///
/// - 请求成功后先收到 `start`（partial 是初始 output），随后是增量事件；正常结束推
///   `done`，失败推 `error` 并结束流；
/// - `error` 的 `ErrorReason` 在取消令牌已触发时为 `Aborted`，否则为 `Error`；
///   `error_message` 是 `GoogleFailure` 的显示文本。
///
/// 缺少 API key 在这里**不会**同步失败（与 [`stream_simple`] 不同），而是在流上产生
/// error 事件。
pub fn stream(
    model: &Model,
    context: &TranscriptContext,
    options: GoogleOptions,
) -> AssistantMessageEventStream {
    stream_with_transport(model, context, options, None)
}

fn stream_with_transport(
    model: &Model,
    context: &TranscriptContext,
    options: GoogleOptions,
    mut pinned: Option<Arc<dyn HttpClient>>,
) -> AssistantMessageEventStream {
    let hosted_failure = pinned
        .as_mut()
        .map(|transport| {
            super::hosted_request_id::HostedFailure::wrap(
                &model.provider,
                options.base.api_key.as_deref(),
                true,
                transport,
                options
                    .base
                    .on_response
                    .clone()
                    .map(|cb| (cb, model.clone())),
            )
        })
        .unwrap_or_default();
    let event_stream = AssistantMessageEventStream::new();
    let model = model.clone();
    let context = context.clone();
    let stream_for_task = event_stream.clone();
    spawn_forward(async move {
        let signal = options.base.signal.clone();
        let mut output = create_output(&model);
        match run_stream(
            &model,
            &context,
            options,
            pinned,
            &stream_for_task,
            &mut output,
        )
        .await
        {
            Ok(()) => {}
            Err(error) => {
                output.stop_reason = if signal.as_ref().is_some_and(|s| s.is_cancelled()) {
                    StopReason::Aborted
                } else {
                    StopReason::Error
                };
                let retry = crate::utils::provider_retry::RateLimitRetry::from_message(&output);
                output.error_message = Some(hosted_failure.message_with_retry(
                    error.display(),
                    output.stop_reason == StopReason::Aborted,
                    retry,
                ));
                let reason = if output.stop_reason == StopReason::Aborted {
                    ErrorReason::Aborted
                } else {
                    ErrorReason::Error
                };
                let _ = stream_for_task.push(AssistantMessageEvent::Error {
                    reason,
                    error: Box::new(output),
                });
                stream_for_task.end_without_result();
            }
        }
    });
    event_stream
}

// 初始消息只用于 `start` 事件的 partial 和后续增量累积：`stop_reason` 先置 Pending，
// 收到 finishReason 后由 `handle_google_chunk` 改写；`api` 是固定判别串（不是 model.api），
// `timestamp` 是请求开始时刻。最终消息的 `duration_ms` 由事件流按自己的开始时间补写，
// 前提是 `timestamp` 不早于流的开始时间。
fn create_output(model: &Model) -> AssistantMessage {
    AssistantMessage {
        role: AssistantRole::Assistant,
        content: Vec::new(),
        api: "google-generative-ai".into(),
        provider: model.provider.clone(),
        model: model.id.clone(),
        usage: Usage::default(),
        stop_reason: StopReason::Pending,
        timestamp: now_unix_ms(),
        ..AssistantMessage::default()
    }
}

async fn run_stream(
    model: &Model,
    context: &TranscriptContext,
    mut options: GoogleOptions,
    pinned: Option<Arc<dyn HttpClient>>,
    event_stream: &AssistantMessageEventStream,
    output: &mut AssistantMessage,
) -> Result<(), GoogleFailure> {
    // 注册时固定的传输必须覆盖请求级路由和 fetch。直连仍不接受自定义 fetch。
    if let Some(transport) = pinned {
        options.base.upstream_gateway = None;
        options.base.fetch = Some(transport);
    } else if options.base.upstream_gateway.is_none() && options.base.fetch.is_some() {
        return Err(GoogleFailure::new(
            "Custom fetch is not supported by the Google Generative AI adapter",
        ));
    }
    let api_key = request_api_key(model, &options.base).map_err(GoogleFailure::new)?;
    // 客户端只是构造参数（模式、key、baseUrl、头），不建立连接；URL 在 request_stream
    // 里按 model / 请求级 httpOptions 重新计算。
    let client = create_gemini_client(
        model,
        api_key,
        options.base.headers.as_ref(),
        options.base.identity.as_ref(),
    );
    // 阶段 2：构造请求体。system 消息先收敛成单条 systemInstruction；build_params 负责
    // 消息/工具/思考配置转换，on_payload 可以整体替换结果（返回 None 表示不改）。
    let normalized_context = collapse_system_messages(context);
    let params_options = GoogleParamsOptions {
        temperature: options.base.temperature,
        max_tokens: options.base.max_tokens,
        tool_choice: options.tool_choice.clone(),
        thinking: options.thinking.clone(),
        signal_aborted: options
            .base
            .signal
            .as_ref()
            .is_some_and(|signal| signal.is_cancelled()),
    };
    let params = build_params(model, &normalized_context, &params_options)
        .map_err(|error| GoogleFailure::new(error.message))?;
    let params = super::body_extensions::google_payload(params, model, &options.base).await;

    // 阶段 3：发请求并拿到响应体流。重试只覆盖“等到响应头”这一段（见 request_stream）；
    // 读 body 阶段的错误由 read_google_events 处理，不会重试。start 事件在拿到流之后
    // 才推，与 TS 的顺序一致。
    let mut retry = None;
    let response =
        request_stream_with_retry_hint(&client, &params, &options.base, &mut retry).await;
    if let Some(hint) = retry {
        hint.record(output);
    }
    let body = response?;
    let _ = event_stream.push(AssistantMessageEvent::Start {
        partial: Box::new(output.clone()),
    });
    // 阶段 4：逐 chunk 读 SSE。回调返回 Ok(true) 会立即停止读取；chunk 处理错误先暂存成
    // stream_error（闭包的错误类型固定是 GoogleFailure），等读取返回后再统一返回。
    let mut state = GoogleStreamState::default();
    let on_provider_event = options.base.on_provider_stream_event.clone();
    let model_for_events = model.clone();
    let mut stream_error: Option<GoogleFailure> = None;
    let result = read_google_events(body, options.base.signal.clone(), |chunk| {
        // TS 顺序：先回调 onProviderStreamEvent（拿到原始 chunk），再进入状态机。
        if let Some(callback) = &on_provider_event {
            callback(chunk.clone(), &model_for_events);
        }
        if let Err(error) = handle_google_chunk(model, output, event_stream, &mut state, &chunk) {
            stream_error = Some(GoogleFailure::new(error.message));
            return Ok(true);
        }
        Ok(false)
    })
    .await;
    if let Some(error) = stream_error {
        return Err(error);
    }
    result?;

    // 阶段 5：终态。流可能停在块中间，先补发对应的 end 事件；随后按 TS 的顺序检查取消、
    // 是否缺少 finishReason、以及 aborted/error 停止原因。
    if let Some(kind) = state.current_block {
        finish_google_block(kind, output, event_stream);
    }

    // 取消令牌可能在读完流之后才被观察到；TS 在这里检查 signal.aborted。
    if options
        .base
        .signal
        .as_ref()
        .is_some_and(|signal| signal.is_cancelled())
    {
        return Err(GoogleFailure::new("Request was aborted"));
    }
    // 一个 chunk 都没带 finishReason：TS 视为错误，避免把“空回复”当成正常结束。
    if output.stop_reason == StopReason::Pending {
        return Err(GoogleFailure::new(
            "Google stream ended without a finish reason",
        ));
    }
    // 模型侧给出的 aborted/error 停止原因没有独立的错误来源，改用 raw_stop_reason 拼出
    // 用户可见文案；没有 raw 值时用固定文案。
    if matches!(output.stop_reason, StopReason::Aborted | StopReason::Error) {
        let error_message = match &output.raw_stop_reason {
            Some(raw) => format!("Provider stopped with: {raw}"),
            None => "An unknown error occurred".to_string(),
        };
        return Err(GoogleFailure::new(error_message));
    }
    // 到这里 stop_reason 必为 Stop/Length/ToolUse/Deferred 之一，可以映射成 done 事件。
    let _ = event_stream.push(AssistantMessageEvent::Done {
        reason: done_reason(output.stop_reason),
        message: Box::new(output.clone()),
    });
    event_stream.end_without_result();
    Ok(())
}

// 把内部 StopReason 投射成 done 事件允许的子集。Pending/Aborted/Error 已在调用前被拒绝，
// 因此落到默认分支的只可能是 Stop。
fn done_reason(stop_reason: StopReason) -> crate::types::DoneReason {
    match stop_reason {
        StopReason::Length => crate::types::DoneReason::Length,
        StopReason::ToolUse => crate::types::DoneReason::ToolUse,
        StopReason::Deferred => crate::types::DoneReason::Deferred,
        _ => crate::types::DoneReason::Stop,
    }
}

/// 将简单选项转换为 Google 的生成配置，再启动流式请求。
pub fn stream_simple(
    model: &Model,
    context: &TranscriptContext,
    options: SimpleStreamOptions,
) -> Result<AssistantMessageEventStream, AiError> {
    simple_options(model, context, options).map(|options| stream(model, context, options))
}

fn simple_options(
    model: &Model,
    context: &TranscriptContext,
    options: SimpleStreamOptions,
) -> Result<GoogleOptions, AiError> {
    let api_key = request_api_key(model, &options.base)
        .map_err(|message| AiError::new(AiErrorKind::Auth, message))?;
    let base = build_base_options(model, context, Some(&options), api_key);
    let tool_choice = options.tool_choice.map(|choice| match choice {
        crate::types::ToolChoice::Auto => "auto".to_string(),
        crate::types::ToolChoice::None => "none".to_string(),
    });

    let thinking = build_simple_google_thinking(model, context, &options)?;
    Ok(GoogleOptions {
        base,
        tool_choice,
        thinking: Some(thinking),
    })
}

fn now_unix_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// `google-generative-ai.lazy.ts`：`lazyApi(() => import("./google-generative-ai.ts"))`。
///
/// # 两个入口的差异
///
/// - `stream`：把 API 专属字段从 [`StreamOptions::extra`] 解析成 [`GoogleOptions`]
///   （见 [`google_options_from_stream_options`]），其余字段原样传递；
/// - `stream_simple`：同步 `Err`（缺 key、思考等级映射失败）没有 `Result` 通道可返回，
///   用 [`lazy_stream_error`] 映射成流上的 `error` 事件。
pub fn google_generative_ai_api() -> Arc<dyn ProviderStreams> {
    Arc::new(GoogleGenerativeAiProvider { pinned: None })
}

/// 为托管渠道固定传输。传输层负责验证目标并附加账号凭据，调用方只能提供占位密钥。
pub fn google_generative_ai_with_transport(
    transport: Arc<dyn HttpClient>,
) -> Arc<dyn ProviderStreams> {
    Arc::new(GoogleGenerativeAiProvider {
        pinned: Some(transport),
    })
}

struct GoogleGenerativeAiProvider {
    pinned: Option<Arc<dyn HttpClient>>,
}

impl ProviderStreams for GoogleGenerativeAiProvider {
    fn stream(
        &self,
        model: &Model,
        context: &TranscriptContext,
        options: StreamOptions,
    ) -> AssistantMessageEventStream {
        stream_with_transport(
            model,
            context,
            google_options_from_stream_options(options),
            self.pinned.clone(),
        )
    }

    fn stream_simple(
        &self,
        model: &Model,
        context: &TranscriptContext,
        options: SimpleStreamOptions,
    ) -> AssistantMessageEventStream {
        match simple_options(model, context, options) {
            Ok(opts) => stream_with_transport(model, context, opts, self.pinned.clone()),
            Err(error) => lazy_stream_error(model, error),
        }
    }
}

/// [`StreamOptions`] → [`GoogleOptions`]：API 专属字段从 `extra` 里按 TS 字段名取。
///
/// - `"toolChoice"`：字符串，原样写入 `tool_choice`（合法值 `"auto"`/`"none"`/`"any"`；
///   没有 strict 工具时，未知的非空值由 `map_tool_choice` 回退成 `AUTO`）；
/// - `"thinking"`：交给 [`parse_google_thinking`]。
///
/// `extra` 被整体取出（`std::mem::take`）：未识别的键不会进入请求，也不会留在
/// `base.extra` 里。
pub fn google_options_from_stream_options(mut options: StreamOptions) -> GoogleOptions {
    let extra = std::mem::take(&mut options.extra);
    let tool_choice = extra
        .get("toolChoice")
        .and_then(Value::as_str)
        .map(str::to_string);
    let thinking = parse_google_thinking(extra.get("thinking"));
    GoogleOptions {
        base: options,
        tool_choice,
        thinking,
    }
}

/// 解析 `thinking: { enabled, budgetTokens?, level? }`。
///
/// 接受的形状：
///
/// ```text
/// { "enabled": bool, "budgetTokens": number, "level": "MINIMAL" | "LOW" | "MEDIUM" | "HIGH" }
/// ```
///
/// - 非对象（含 `null`）→ `None`；
/// - `enabled` 缺失按 `false`，因此 `{}` 与 `{ "enabled": false }` 等价；
/// - `budgetTokens` 用 `f64` 读取，非数字 → `None`；`-1` 是动态预算、`0` 表示关闭，
///   这两个值的语义由 Gemini API 协议解释；`google_shared::build_params` 只决定是否发送该
///   字段（`level` 优先于 `budgetTokens`，且仅当 `enabled` 与模型支持 reasoning 时才写入
///   `thinkingConfig.thinkingBudget`）；
/// - `level` 区分大小写，未知字符串解析成 `Unspecified` 而不报错。
pub fn parse_google_thinking(value: Option<&Value>) -> Option<GoogleThinkingOption> {
    let value = value?;
    let object = value.as_object()?;
    Some(GoogleThinkingOption {
        enabled: object
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        budget_tokens: object.get("budgetTokens").and_then(Value::as_f64),
        level: object
            .get("level")
            .and_then(Value::as_str)
            .map(crate::api::google_shared::GoogleApiThinkingLevel::parse),
    })
}
