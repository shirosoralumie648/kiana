//! 协调 Bedrock 请求、事件解码和流结束。正常完成与出错都需要让下游收到终态。

use super::client_config::resolve_client_config;
use super::event_stream::{DecodedEventStreamItem, eventstream_message_to_item};
use super::failure::{
    BedrockFailure, append_bedrock_failure_diagnostic, format_bedrock_error,
    normalize_diagnostic_value, now_unix_ms,
};
use super::http::{http_failure, next_chunk, resolve_client};
use super::model::resolve_cache_retention;
use super::options::BedrockOptions;
use super::request::build_command_input;
use super::retry::{FirstEvent, bedrock_max_attempts, send_with_retry};
use super::stream_items::{
    OpenBlocks, ReceiptState, flush_open_blocks, handle_stream_item_with_receipt,
};
use crate::api::lazy::lazy_stream_error;
use crate::api::lazy::spawn_forward;
use crate::api::upstream_gateway::unsupported_adapter_error;
use crate::event_stream::AssistantMessageEventStream;
use crate::types::{
    AssistantMessage, AssistantMessageEvent, AssistantRole, ErrorReason, Model, StopReason,
    TranscriptContext, Usage,
};
use crate::utils::transcript::collapse_system_messages;
use indexmap::IndexMap;
use serde_json::Value;

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// `stream(model, context, options)`。
///
/// 同步返回事件流；真正的请求在后台任务里执行（`spawn_forward`）。后台任务构造初始
/// [`AssistantMessage`]（`api` 固定为 `"bedrock-converse-stream"`），调用
/// `run_stream`；任何失败都转交 `finish_stream_error`，保证流一定以 `done` 或
/// `error` 事件结束。
///
/// `output`、`open_blocks` 与 request id 由后台任务独占，不需要加锁；调用方只消费
/// 事件流。
pub fn stream(
    model: &Model,
    context: &TranscriptContext,
    options: BedrockOptions,
) -> AssistantMessageEventStream {
    if options.base.upstream_gateway.is_some() {
        return lazy_stream_error(model, unsupported_adapter_error("bedrock-converse-stream"));
    }
    let event_stream = AssistantMessageEventStream::new();
    let model = model.clone();
    let context = context.clone();
    let stream_for_task = event_stream.clone();
    spawn_forward(async move {
        let mut output = AssistantMessage {
            role: AssistantRole::Assistant,
            content: Vec::new(),
            api: "bedrock-converse-stream".into(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            usage: Usage::default(),
            stop_reason: StopReason::Pending,
            timestamp: now_unix_ms(),
            ..AssistantMessage::default()
        };
        let mut open_blocks: OpenBlocks = IndexMap::new();
        let mut response_request_id: Option<String> = None;
        let mut observed_raw_response = false;
        match run_stream(
            &model,
            &context,
            &options,
            &stream_for_task,
            &mut output,
            &mut open_blocks,
            &mut response_request_id,
            &mut observed_raw_response,
        )
        .await
        {
            Ok(()) => {}
            Err(failure) => {
                finish_stream_error(
                    &options,
                    &stream_for_task,
                    &mut output,
                    &mut open_blocks,
                    failure,
                    response_request_id.as_deref(),
                );
            }
        }
    });
    event_stream
}

/// 测试/嵌入用入口：用给定的流项驱动完整的事件循环（流项可视为 mock 的 SDK 流）。
///
/// `items` 的 `Ok(Value)` 是一条 `ConverseStreamOutput` 项（例如
/// `{"messageStart":{"role":"assistant"}}`）；`Err` 表示迭代器抛出（modeled mid-stream
/// exception / unmodeled error）。
///
/// 与 `run_stream` 的尾部逻辑一致：先逐项回调 `on_provider_stream_event`，再用与
/// [`handle_stream_item`](super::handle_stream_item) 共用的状态机处理事件。
/// 结束后检查取消令牌、`stop_reason` 是否仍为 `pending`、
/// 是否落在 error/aborted；成功则 flush 并推 `done`，失败走
/// `finish_stream_error`。
///
/// `context` 当前不参与状态机，只为与 [`stream`] 保持相同签名而保留。
pub fn stream_with_items(
    model: &Model,
    context: &TranscriptContext,
    options: BedrockOptions,
    response_request_id: Option<String>,
    items: Vec<Result<Value, BedrockFailure>>,
) -> AssistantMessageEventStream {
    let event_stream = AssistantMessageEventStream::new();
    let model = model.clone();
    let _context = context.clone();
    let stream_for_task = event_stream.clone();
    spawn_forward(async move {
        let mut output = AssistantMessage {
            role: AssistantRole::Assistant,
            content: Vec::new(),
            api: "bedrock-converse-stream".into(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            usage: Usage::default(),
            stop_reason: StopReason::Pending,
            timestamp: now_unix_ms(),
            ..AssistantMessage::default()
        };
        let mut open_blocks: OpenBlocks = IndexMap::new();
        let mut receipt = ReceiptState::default();
        let request_id = response_request_id;
        let signal = options.base.signal.clone();

        let mut failure: Option<BedrockFailure> = None;
        for item in items {
            match item {
                Ok(item) => {
                    if let Some(callback) = &options.base.on_provider_stream_event {
                        callback(item.clone(), &model);
                    }
                    if let Err(error) = handle_stream_item_with_receipt(
                        &model,
                        &mut output,
                        &stream_for_task,
                        &mut open_blocks,
                        &item,
                        &mut receipt,
                    ) {
                        failure = Some(error);
                        break;
                    }
                }
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        if failure.is_none() {
            if signal
                .as_ref()
                .is_some_and(tokio_util::sync::CancellationToken::is_cancelled)
            {
                failure = Some(BedrockFailure::Aborted(
                    crate::http::reqwest_client::ABORTED_MESSAGE.into(),
                ));
            } else if output.stop_reason == StopReason::Pending {
                failure = Some(BedrockFailure::named(
                    "Error",
                    "Bedrock stream ended without a stop reason",
                ));
            } else if matches!(output.stop_reason, StopReason::Error | StopReason::Aborted) {
                failure = Some(BedrockFailure::named(
                    "Error",
                    output
                        .error_message
                        .clone()
                        .unwrap_or_else(|| "An unknown error occurred".into()),
                ));
            }
        }
        match failure {
            None => {
                flush_open_blocks(&mut open_blocks, &mut output);
                let _ = stream_for_task.push(AssistantMessageEvent::Done {
                    reason: done_reason(output.stop_reason),
                    message: Box::new(output),
                });
                stream_for_task.end_without_result();
            }
            Some(failure) => {
                finish_stream_error(
                    &options,
                    &stream_for_task,
                    &mut output,
                    &mut open_blocks,
                    failure,
                    request_id.as_deref(),
                );
            }
        }
    });
    event_stream
}

/// catch 分支：flush、改写 stopReason/errorMessage、追加诊断并 push error 事件。
///
/// 规则：取消令牌已触发或失败本身是 Aborted → `stop_reason = aborted`；否则
/// `stop_reason = error`。只有 error 分支追加 `bedrock_response_failure` 诊断
/// （aborted 不追加）。无论哪种情况都推送 `Error` 事件并关闭流，因此调用方一定能
/// 收到终止事件。
///
/// `fallback_request_id` 来自响应头；错误自身没有 requestId 时用它补诊断。
fn finish_stream_error(
    options: &BedrockOptions,
    event_stream: &AssistantMessageEventStream,
    output: &mut AssistantMessage,
    open_blocks: &mut OpenBlocks,
    failure: BedrockFailure,
    fallback_request_id: Option<&str>,
) {
    flush_open_blocks(open_blocks, output);
    output.stop_reason = if options
        .base
        .signal
        .as_ref()
        .is_some_and(tokio_util::sync::CancellationToken::is_cancelled)
        || failure.is_aborted()
    {
        StopReason::Aborted
    } else {
        StopReason::Error
    };
    output.error_message = Some(format_bedrock_error(&failure));
    if output.stop_reason == StopReason::Error {
        append_bedrock_failure_diagnostic(output, &failure, fallback_request_id);
    }
    let reason = if output.stop_reason == StopReason::Aborted {
        ErrorReason::Aborted
    } else {
        ErrorReason::Error
    };
    let _ = event_stream.push(AssistantMessageEvent::Error {
        reason,
        error: Box::new(output.clone()),
    });
    event_stream.end_without_result();
}

/// 执行一次 ConverseStream 请求并驱动事件循环（[`stream`] 的后台主体）。
///
/// 阶段：
///
/// 1. 预处理：折叠中途 system 消息、解析客户端配置、读取 strict 模式与缓存策略、
///    [`build_command_input`] 生成命令输入，再允许 `on_payload` 整体替换它。
/// 2. 发送与重试：在 `AWS_MAX_ATTEMPTS` 上限内循环“构造请求（每次重新签名）→ 发送 →
///    非 2xx 分类 → 首帧预读”。传输失败、可重试的非 2xx 与可重试的首帧错误会退避重试。
/// 3. 响应回调：首帧成功后才记录 request id 并调用 `on_response`（TS 的 deserialize
///    中间件对非 2xx 不会回调）。
/// 4. 事件循环：严格按到达顺序一次处理一项（首帧 → 消息队列 → 继续读 chunk），保证
///    同一 chunk 里的后续错误排在前面的正常事件之后；`Skip` 项被忽略。
/// 5. 收尾：检查取消/缺少 stop reason/错误停止原因，flush 未关闭的块并推 `done`。
///
/// `response_request_id` 与 `observed_raw_response` 是输出参数：前者供 catch 分支做
/// 诊断 fallback；后者记录 `on_response` 已回调（本文件内目前只写不读）。
///
/// 错误：失败路径以 [`BedrockFailure`] 返回，由调用方统一转成 error 事件，此时本函数
/// 不结束事件流；成功路径则自行推送 `done` 并调用 `end_without_result`。
#[allow(clippy::too_many_arguments)]
async fn run_stream(
    model: &Model,
    context: &TranscriptContext,
    options: &BedrockOptions,
    event_stream: &AssistantMessageEventStream,
    output: &mut AssistantMessage,
    open_blocks: &mut OpenBlocks,
    response_request_id: &mut Option<String>,
    observed_raw_response: &mut bool,
) -> Result<(), BedrockFailure> {
    // 中途 system 消息先折叠进首条，convert_messages 随后把首条剔除、单独发 system。
    let normalized_context = collapse_system_messages(context);
    let config = resolve_client_config(model, options);
    let supports_strict_mode = model
        .compat
        .as_ref()
        .and_then(|compat| compat.get("supportsStrictMode"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cache_retention =
        resolve_cache_retention(options.base.cache_retention, options.base.env.as_ref());

    let mut command_input = build_command_input(
        model,
        &normalized_context,
        cache_retention,
        options,
        supports_strict_mode,
    )
    .map_err(|error| BedrockFailure::named("Error", error.message))?;
    if let Some(next) = crate::request_policy::cache::apply_payload(
        &options.base,
        command_input.clone(),
        model,
        true,
    )
    .await
    {
        command_input = next;
    }

    let client = resolve_client(&options.base)?;
    let max_attempts = bedrock_max_attempts(&options.base)?;
    let (http_response, mut first_event) = send_with_retry(
        model,
        &config,
        &command_input,
        options,
        client.as_ref(),
        max_attempts,
        observed_raw_response,
    )
    .await?;

    // 只有拿到首帧后才记录 request id；与 TS 的 deserialize 中间件顺序一致。
    *response_request_id = normalize_diagnostic_value(
        http_response
            .headers
            .get("x-amzn-requestid")
            .map(String::as_str),
    );
    // TS 的 onResponse 是 deserialize 中间件，`await next(args)` 对非 2xx 会先抛错，
    // 因此失败请求不会触发回调。
    if let Some(on_response) = &options.base.on_response {
        on_response(http_response.clone(), model);
        *observed_raw_response = true;
    }

    process_response_items(
        model,
        options,
        event_stream,
        output,
        open_blocks,
        &mut first_event,
    )
    .await?;

    // 结束后的三条例外按 TS 顺序检查：取消 > 缺 stop reason > error/aborted 停止原因。
    if options
        .base
        .signal
        .as_ref()
        .is_some_and(|signal| signal.is_cancelled())
    {
        return Err(BedrockFailure::Aborted(
            crate::http::reqwest_client::ABORTED_MESSAGE.into(),
        ));
    }
    if output.stop_reason == StopReason::Pending {
        return Err(BedrockFailure::named(
            "Error",
            "Bedrock stream ended without a stop reason",
        ));
    }
    if matches!(output.stop_reason, StopReason::Error | StopReason::Aborted) {
        return Err(BedrockFailure::named(
            "Error",
            output
                .error_message
                .clone()
                .unwrap_or_else(|| "An unknown error occurred".into()),
        ));
    }

    // 兜底 flush：正常流所有块都已 stop；截断流里未关闭的 redacted 签名靠这里保留。
    flush_open_blocks(open_blocks, output);
    let _ = event_stream.push(AssistantMessageEvent::Done {
        reason: done_reason(output.stop_reason),
        message: Box::new(output.clone()),
    });
    event_stream.end_without_result();
    Ok(())
}

async fn process_response_items(
    model: &Model,
    options: &BedrockOptions,
    event_stream: &AssistantMessageEventStream,
    output: &mut AssistantMessage,
    open_blocks: &mut OpenBlocks,
    first_event: &mut FirstEvent,
) -> Result<(), BedrockFailure> {
    let FirstEvent {
        item: pending_item,
        messages: pending_messages,
        body,
        decoder,
    } = first_event;
    let mut finished = false;
    let mut receipt = ReceiptState::default();
    loop {
        // 一次只处理一条消息：同一 chunk 里的后续错误必须排在前面的正常事件之后。
        let decoded = if let Some(item) = pending_item.take() {
            Some(Ok(DecodedEventStreamItem::Item(item)))
        } else if let Some(message) = pending_messages.pop_front() {
            Some(eventstream_message_to_item(&message))
        } else if finished {
            None
        } else {
            match next_chunk(body, options.base.signal.as_ref()).await {
                Ok(Some(bytes)) => {
                    let messages = decoder
                        .push(&bytes)
                        .map_err(|message| BedrockFailure::named("Error", message))?;
                    pending_messages.extend(messages);
                    continue;
                }
                Ok(None) => {
                    finished = true;
                    continue;
                }
                Err(error) => return Err(http_failure(error, options.base.signal.as_ref())),
            }
        };
        let Some(decoded) = decoded else {
            break;
        };
        match decoded.map_err(|message| BedrockFailure::named("Error", message))? {
            DecodedEventStreamItem::Item(item) => {
                if let Some(callback) = &options.base.on_provider_stream_event {
                    callback(item.clone(), model);
                }
                handle_stream_item_with_receipt(
                    model,
                    output,
                    event_stream,
                    open_blocks,
                    &item,
                    &mut receipt,
                )?;
            }
            DecodedEventStreamItem::Skip => {}
            DecodedEventStreamItem::Exception(failure) | DecodedEventStreamItem::Error(failure) => {
                return Err(failure);
            }
        }
    }
    Ok(())
}

/// 把内部 [`StopReason`] 映射成流 `done` 事件里的 [`crate::types::DoneReason`]。
///
/// 只有 length/toolUse/deferred 单独成类，其余（stop/error/aborted/pending）都归为
/// Stop——错误路径实际上不会走到这里（会先转成 error 事件）。
fn done_reason(stop_reason: StopReason) -> crate::types::DoneReason {
    match stop_reason {
        StopReason::Length => crate::types::DoneReason::Length,
        StopReason::ToolUse => crate::types::DoneReason::ToolUse,
        StopReason::Deferred => crate::types::DoneReason::Deferred,
        _ => crate::types::DoneReason::Stop,
    }
}
