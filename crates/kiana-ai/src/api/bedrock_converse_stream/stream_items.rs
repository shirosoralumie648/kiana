//! 按内容块索引拼接文本、推理和工具参数增量，把 Bedrock 停止原因映射为统一的消息状态。

#[path = "metadata.rs"]
mod metadata;
pub(super) use metadata::ReceiptState;
use metadata::handle_metadata;

use super::failure::BedrockFailure;
use crate::event_stream::AssistantMessageEventStream;
use crate::models::calculate_cost;
use crate::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, JsonObject, Model, StopReason,
    TextContent, ToolCall, ToolCallKind,
};
use crate::utils::streaming_json::ToolCallArgumentsStream;
use base64::Engine as _;
use indexmap::IndexMap;
use serde_json::Value;

/// `REDACTED_THINKING_PLACEHOLDER`。
///
/// 收到 `redactedContent` 时写进 `thinking` 正文的可读占位符；真正的密文按字节累积，
/// 最终 base64 编码进 `thinking_signature`（见 `handle_content_block_delta`）。
pub const REDACTED_THINKING_PLACEHOLDER: &str = "[Reasoning redacted]";

/// `mapStopReason(reason)`。
///
/// 返回 `(Kiana stop_reason, 可选错误文本)`。映射关系：
///
/// ```text
/// end_turn / stop_sequence                    -> stop
/// max_tokens / model_context_window_exceeded  -> length
/// tool_use                                    -> toolUse
/// 其它非空字符串                                -> error + "Provider stopped with: <原值>"
/// 空串或缺失                                    -> error（无额外文本）
/// ```
///
/// 第二项只有未知的停止原因才非空，最终写进 `AssistantMessage::error_message`。
pub fn map_stop_reason(reason: Option<&str>) -> (StopReason, Option<String>) {
    match reason {
        Some("end_turn") | Some("stop_sequence") => (StopReason::Stop, None),
        Some("max_tokens") | Some("model_context_window_exceeded") => (StopReason::Length, None),
        Some("tool_use") => (StopReason::ToolUse, None),
        Some(reason) if !reason.is_empty() => (
            StopReason::Error,
            Some(format!("Provider stopped with: {reason}")),
        ),
        _ => (StopReason::Error, None),
    }
}

// ---------------------------------------------------------------------------
// 事件循环
// ---------------------------------------------------------------------------

/// 打开的内容块状态（`OpenBlock`）。
///
/// 只存在于流式过程中，不进入对外的 partial 消息：
///
/// - `content_index`：该块在 [`AssistantMessage::content`] 里的下标（协议给的
///   `contentBlockIndex` 只是 Map 的键，不保证与 content 下标相同）；
/// - `arguments`：工具调用的参数累积器，仅 ToolCall 块有；
/// - `redacted_chunks`：被脱敏思考内容的原始字节，仅在收到 `redactedContent` 后出现。
#[derive(Default)]
pub struct OpenBlock {
    content_index: usize,
    arguments: Option<ToolCallArgumentsStream>,
    redacted_chunks: Option<Vec<u8>>,
}

/// `OpenBlocks`：key = `contentBlockIndex`。
///
/// 用 [`IndexMap`] 保持插入顺序；`contentBlockStop` 用 `shift_remove` 消费条目，
/// 未关闭的块由 `flush_open_blocks` 在流结束时统一收尾。
pub type OpenBlocks = IndexMap<u64, OpenBlock>;

/// 处理一个（已解码的）ConverseStream 项。
///
/// 分派顺序严格按 TS 的 if/else 链：`messageStart` → `contentBlockStart` →
/// `contentBlockDelta` → `contentBlockStop` → `messageStop` → `metadata` → 五个
/// `*Exception` 键。其它形状被忽略。
///
/// 失败：`messageStart` 的 role 不是 `"assistant"` 时返回 Named Error；五个
/// `*Exception` 键返回 [`BedrockFailure::Value`]（JSON stringify 后的裸对象），由调用方
/// 终止流。返回 `Err` 表示整条流不可继续，不是“跳过这一项”。
pub fn handle_stream_item(
    model: &Model,
    output: &mut AssistantMessage,
    stream: &AssistantMessageEventStream,
    open_blocks: &mut OpenBlocks,
    item: &Value,
) -> Result<(), BedrockFailure> {
    let previous_total = output.usage.total_tokens;
    let result = handle_stream_item_with_receipt(
        model,
        output,
        stream,
        open_blocks,
        item,
        &mut ReceiptState::default(),
    );
    if let Some(usage) = item
        .get("metadata")
        .and_then(|v| v.get("usage"))
        .filter(|v| v.is_object())
    {
        let input = usage
            .get("inputTokens")
            .and_then(crate::api::usage_token_count);
        let read = usage
            .get("cacheReadInputTokens")
            .and_then(crate::api::usage_token_count);
        if input.is_none() || read.is_none() {
            if usage
                .get("totalTokens")
                .and_then(crate::api::usage_token_count)
                .is_none()
            {
                output.usage.total_tokens = previous_total;
            }
            output.usage.cache_read_evidence = Some(crate::types::CacheReadEvidence {
                legacy_unknown: true,
                ..Default::default()
            });
        }
    }
    result
}

pub(super) fn handle_stream_item_with_receipt(
    model: &Model,
    output: &mut AssistantMessage,
    stream: &AssistantMessageEventStream,
    open_blocks: &mut OpenBlocks,
    item: &Value,
    receipt: &mut ReceiptState,
) -> Result<(), BedrockFailure> {
    let object = item.as_object();
    let get = |key: &str| object.and_then(|object| object.get(key));

    if let Some(message_start) = get("messageStart") {
        let role = message_start.get("role").and_then(Value::as_str);
        // role 不对说明请求/响应配错了对端，必须终止流而不是忽略。
        if role != Some("assistant") {
            return Err(BedrockFailure::named(
                "Error",
                "Unexpected assistant message start but got user message start instead",
            ));
        }
        let _ = stream.push(AssistantMessageEvent::Start {
            partial: Box::new(output.clone()),
        });
    } else if let Some(event) = get("contentBlockStart") {
        handle_content_block_start(event, open_blocks, output, stream);
    } else if let Some(event) = get("contentBlockDelta") {
        handle_content_block_delta(event, open_blocks, output, stream);
    } else if let Some(event) = get("contentBlockStop") {
        handle_content_block_stop(event, open_blocks, output, stream);
    } else if let Some(message_stop) = get("messageStop") {
        let reason = message_stop.get("stopReason").and_then(Value::as_str);
        output.raw_stop_reason = reason.map(str::to_string);
        let (stop_reason, error_message) = map_stop_reason(reason);
        output.stop_reason = stop_reason;
        if let Some(error_message) = error_message {
            output.error_message = Some(error_message);
        }
    } else if let Some(metadata) = get("metadata") {
        handle_metadata(metadata, model, output, receipt);
    } else if let Some(exception) = get("internalServerException") {
        // 流内 modeled 异常以裸对象出现；TS 直接 throw 该对象，message 取 stringify。
        return Err(bare_exception_failure(exception));
    } else if let Some(exception) = get("modelStreamErrorException") {
        return Err(bare_exception_failure(exception));
    } else if let Some(exception) = get("validationException") {
        return Err(bare_exception_failure(exception));
    } else if let Some(exception) = get("throttlingException") {
        return Err(bare_exception_failure(exception));
    } else if let Some(exception) = get("serviceUnavailableException") {
        return Err(bare_exception_failure(exception));
    }
    Ok(())
}

fn bare_exception_failure(value: &Value) -> BedrockFailure {
    // TS 的 `throw item.throttlingException` 抛的是裸对象：`safeJsonStringify(value)`。
    BedrockFailure::Value {
        message: kiana_json::js_object::stringify(value),
    }
}

/// 处理 `contentBlockStart`：目前只有 `toolUse` 会建块。
///
/// 文本与思考块没有 start 事件，它们在第一个 delta 到来时才隐式创建。这里把新的
/// ToolCall 追加到 output，并在 `OpenBlocks` 里登记 content 下标与参数累积器；
/// `contentBlockIndex` 或 `start.toolUse` 缺失时直接返回（与 TS 的可选链容错一致）。
fn handle_content_block_start(
    event: &Value,
    open_blocks: &mut OpenBlocks,
    output: &mut AssistantMessage,
    stream: &AssistantMessageEventStream,
) {
    let Some(index) = event.get("contentBlockIndex").and_then(Value::as_f64) else {
        return;
    };
    let Some(start) = event.get("start") else {
        return;
    };
    let Some(tool_use) = start.get("toolUse") else {
        return;
    };
    let id = tool_use
        .get("toolUseId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let name = tool_use.get("name").and_then(Value::as_str).unwrap_or("");
    output
        .content
        .push(AssistantContentBlock::ToolCall(ToolCall {
            kind_tool_call: ToolCallKind::ToolCall,
            id: id.to_string(),
            name: name.to_string(),
            arguments: JsonObject::new(),
            ..ToolCall::default()
        }));
    let content_index = output.content.len() - 1;
    // 记录的是 output.content 的下标；协议里的 index 只是 OpenBlocks 的键。
    open_blocks.insert(
        index as u64,
        OpenBlock {
            content_index,
            arguments: Some(ToolCallArgumentsStream::new()),
            redacted_chunks: None,
        },
    );
    let _ = stream.push(AssistantMessageEvent::ToolCallStart {
        content_index,
        partial: Box::new(output.clone()),
    });
}

/// 处理 `contentBlockDelta`：按 `text` → `toolUse` → `reasoningContent` 的顺序分派。
///
/// 首个 delta 会隐式创建对应内容块（工具调用除外，它在 start 时已创建）：
///
/// - text：新建空 Text 块并推 `text_start`，随后累加并推 `text_delta`；
/// - toolUse：只有已存在 ToolCall 且带参数累积器时才处理。增量交给
///   `ToolCallArgumentsStream::append`，解析出的 partial 参数写回消息块，并推
///   `toolcall_delta`；
/// - reasoningContent：新建 Thinking 块（signature 初始为空串），累加 `text`、追加
///   `signature`；遇到 `redactedContent` 时置 `redacted = true`、清空签名、正文插入
///   [`REDACTED_THINKING_PLACEHOLDER`] 并推一次占位 delta，同时把字节累积到
///   `OpenBlock::redacted_chunks`（真正的 base64 在 stop/flush 时才写入签名）。
///
/// `open_exists` 在分派前计算：text/reasoning 分支用它决定是否新建块；toolUse 分支
/// 还额外检查 content 块的类型与累积器是否存在。
fn handle_content_block_delta(
    event: &Value,
    open_blocks: &mut OpenBlocks,
    output: &mut AssistantMessage,
    stream: &AssistantMessageEventStream,
) {
    let Some(index) = event.get("contentBlockIndex").and_then(Value::as_f64) else {
        return;
    };
    let index = index as u64;
    let Some(delta) = event.get("delta") else {
        return;
    };
    // 先记录是否已有 open 块：text/reasoning 分支需要据此决定是否新建。
    let open_exists = open_blocks.contains_key(&index);

    // 文本块没有 start 事件：第一个 delta 到来时创建。
    if let Some(text) = delta.get("text").and_then(Value::as_str) {
        if !open_exists {
            output
                .content
                .push(AssistantContentBlock::Text(TextContent {
                    kind_text: crate::types::TextKind::Text,
                    text: String::new(),
                    text_signature: None,
                }));
            let content_index = output.content.len() - 1;
            open_blocks.insert(
                index,
                OpenBlock {
                    content_index,
                    arguments: None,
                    redacted_chunks: None,
                },
            );
            let _ = stream.push(AssistantMessageEvent::TextStart {
                content_index,
                partial: Box::new(output.clone()),
            });
        }
        let open = open_blocks.get(&index).expect("inserted above");
        let content_index = open.content_index;
        if let Some(AssistantContentBlock::Text(block)) = output.content.get_mut(content_index) {
            block.text.push_str(text);
            let _ = stream.push(AssistantMessageEvent::TextDelta {
                content_index,
                delta: text.to_string(),
                partial: Box::new(output.clone()),
            });
        }
        return;
    }

    // 工具调用块在 contentBlockStart 已创建；这里只追加参数增量。
    if let Some(tool_use) = delta.get("toolUse") {
        let is_tool_call = open_blocks
            .get(&index)
            .map(|open| open.arguments.is_some())
            .unwrap_or(false)
            && matches!(
                open_blocks
                    .get(&index)
                    .and_then(|open| output.content.get(open.content_index)),
                Some(AssistantContentBlock::ToolCall(_))
            );
        if is_tool_call {
            let input = tool_use.get("input").and_then(Value::as_str).unwrap_or("");
            let open = open_blocks.get_mut(&index).expect("checked");
            let content_index = open.content_index;
            if let Some(arguments) = open.arguments.as_mut() {
                let parsed = arguments.append(input);
                if let Some(AssistantContentBlock::ToolCall(call)) =
                    output.content.get_mut(content_index)
                {
                    call.arguments = parsed;
                }
            }
            let _ = stream.push(AssistantMessageEvent::ToolCallDelta {
                content_index,
                delta: input.to_string(),
                partial: Box::new(output.clone()),
            });
        }
        return;
    }

    // 思考块同样隐式创建；signature 与 redactedContent 互斥（redacted 置位后忽略签名）。
    if let Some(reasoning) = delta.get("reasoningContent") {
        handle_reasoning_delta(reasoning, index, open_exists, open_blocks, output, stream);
    }
}

fn handle_reasoning_delta(
    reasoning: &Value,
    index: u64,
    open_exists: bool,
    open_blocks: &mut OpenBlocks,
    output: &mut AssistantMessage,
    stream: &AssistantMessageEventStream,
) {
    if !open_exists {
        output.content.push(AssistantContentBlock::Thinking(
            crate::types::ThinkingContent {
                kind_thinking: crate::types::ThinkingKind::Thinking,
                thinking: String::new(),
                thinking_signature: Some(String::new()),
                redacted: None,
            },
        ));
        let content_index = output.content.len() - 1;
        open_blocks.insert(
            index,
            OpenBlock {
                content_index,
                arguments: None,
                redacted_chunks: None,
            },
        );
        let _ = stream.push(AssistantMessageEvent::ThinkingStart {
            content_index,
            partial: Box::new(output.clone()),
        });
    }
    let content_index = open_blocks
        .get(&index)
        .map(|open| open.content_index)
        .unwrap_or(0);
    let mut emitted_text: Option<String> = None;
    let mut emitted_placeholder = false;
    {
        let Some(AssistantContentBlock::Thinking(block)) = output.content.get_mut(content_index)
        else {
            return;
        };
        if let Some(text) = reasoning
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            block.thinking.push_str(text);
            emitted_text = Some(text.to_string());
        }
        if let Some(signature) = reasoning
            .get("signature")
            .and_then(Value::as_str)
            .filter(|signature| !signature.is_empty())
            && block.redacted != Some(true)
        {
            let existing = block.thinking_signature.clone().unwrap_or_default();
            block.thinking_signature = Some(format!("{existing}{signature}"));
        }
        if let Some(redacted) = reasoning.get("redactedContent")
            && let Some(bytes) = bytes_from_json(redacted)
            && !bytes.is_empty()
        {
            // 首次出现 redactedContent：正文只留占位符，密文按块累积。
            if block.redacted != Some(true) {
                block.redacted = Some(true);
                block.thinking_signature = Some(String::new());
                block.thinking.push_str(REDACTED_THINKING_PLACEHOLDER);
                emitted_placeholder = true;
            }
            let open = open_blocks.get_mut(&index).expect("open");
            open.redacted_chunks
                .get_or_insert_with(Vec::new)
                .extend(bytes);
        }
    }
    if let Some(text) = emitted_text {
        let _ = stream.push(AssistantMessageEvent::ThinkingDelta {
            content_index,
            delta: text,
            partial: Box::new(output.clone()),
        });
    }
    // 占位 delta 在真实文本之后单独推送，与 TS 的推送顺序一致。
    if emitted_placeholder {
        let _ = stream.push(AssistantMessageEvent::ThinkingDelta {
            content_index,
            delta: REDACTED_THINKING_PLACEHOLDER.to_string(),
            partial: Box::new(output.clone()),
        });
    }
}

/// 处理 `contentBlockStop`：消费 open 块并推对应的 end 事件。
///
/// 用 `shift_remove` 取走条目，因此重复的 stop 或未知 index 都是无操作。按块类型：
///
/// - Text：推 `text_end`；
/// - Thinking：先把累积的密文编码进 `thinking_signature`，再推 `thinking_end`；
/// - ToolCall：`finish()` 一次参数累积器，写入最终 `arguments`/`arguments_error`，
///   再推 `toolcall_end`。
///
/// end 事件携带的 partial 是处理后的 output 克隆；`ToolCallEnd` 额外携带 tool_call。
fn handle_content_block_stop(
    event: &Value,
    open_blocks: &mut OpenBlocks,
    output: &mut AssistantMessage,
    stream: &AssistantMessageEventStream,
) {
    let Some(index) = event.get("contentBlockIndex").and_then(Value::as_f64) else {
        return;
    };
    let Some(open) = open_blocks.shift_remove(&(index as u64)) else {
        return;
    };
    let content_index = open.content_index;
    match output.content.get(content_index).cloned() {
        Some(AssistantContentBlock::Text(block)) => {
            let _ = stream.push(AssistantMessageEvent::TextEnd {
                content_index,
                content: block.text,
                partial: Box::new(output.clone()),
            });
        }
        Some(AssistantContentBlock::Thinking(block)) => {
            flush_redacted_content(&open, output);
            let block = match output.content.get(content_index) {
                Some(AssistantContentBlock::Thinking(block)) => block.clone(),
                _ => block,
            };
            let _ = stream.push(AssistantMessageEvent::ThinkingEnd {
                content_index,
                content: block.thinking,
                partial: Box::new(output.clone()),
            });
        }
        Some(AssistantContentBlock::ToolCall(_)) => {
            if let Some(arguments) = &open.arguments {
                let finished = arguments.finish();
                if let Some(AssistantContentBlock::ToolCall(call)) =
                    output.content.get_mut(content_index)
                {
                    call.arguments = finished.arguments;
                    call.arguments_error = finished.arguments_error;
                }
            }
            let tool_call = match output.content.get(content_index) {
                Some(AssistantContentBlock::ToolCall(call)) => call.clone(),
                _ => return,
            };
            let _ = stream.push(AssistantMessageEvent::ToolCallEnd {
                content_index,
                tool_call,
                partial: Box::new(output.clone()),
            });
        }
        _ => {}
    }
}

/// 把 `OpenBlock::redacted_chunks` 里的字节 base64 编码进思考块的
/// `thinking_signature`；没有累积过密文时不做任何事。
///
/// 这里只改消息内容块，不推送事件；事件由 stop 或流结束路径负责。
fn flush_redacted_content(open: &OpenBlock, output: &mut AssistantMessage) {
    let Some(chunks) = &open.redacted_chunks else {
        return;
    };
    if let Some(AssistantContentBlock::Thinking(block)) = output.content.get_mut(open.content_index)
    {
        block.thinking_signature = Some(base64::engine::general_purpose::STANDARD.encode(chunks));
    }
}

/// 流结束或失败时收尾所有仍未关闭的块：先编码重加密思考内容，再清空表。
///
/// 服务端可能不发送 `contentBlockStop`（截断的流）就结束；这条路径保证已收到的
/// redacted 字节仍会写进 `thinking_signature`，不会因为块没关闭而丢失。
pub(super) fn flush_open_blocks(open_blocks: &mut OpenBlocks, output: &mut AssistantMessage) {
    for open in open_blocks.values() {
        flush_redacted_content(open, output);
    }
    open_blocks.clear();
}

/// 解析 `redactedContent` 的两种编码。
///
/// JSON 数组按 byte[] 处理：逐元素用 `as u8` 的饱和转换（NaN → 0，越界钳到 0/255）；
/// 字符串按 base64 解码。其它形状或非法 base64 返回 `None`。两种表示都接受，覆盖
/// JSON 数组与 base64 字符串两种输入。
fn bytes_from_json(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(Value::as_f64)
                .map(|value| value as u8)
                .collect(),
        ),
        Value::String(text) => base64::engine::general_purpose::STANDARD.decode(text).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod cache_evidence_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn metadata_fragments_preserve_read_and_allow_zero() {
        let model = Model::default();
        let mut output = AssistantMessage::default();
        let mut receipt = ReceiptState::default();
        handle_metadata(
            &json!({"usage": {"inputTokens": 100, "cacheReadInputTokens": 800, "cacheWriteInputTokens": 100, "cacheDetails": [{"ttl": "1h", "inputTokens": 100}]}}),
            &model,
            &mut output,
            &mut receipt,
        );
        handle_metadata(
            &json!({"usage": {"outputTokens": 20}}),
            &model,
            &mut output,
            &mut receipt,
        );
        assert_eq!(output.usage.cache_write1h, Some(100));
        let evidence = output.usage.cache_read_evidence.as_ref().unwrap();
        assert_eq!(
            (
                evidence.reported_read,
                evidence.reported_prompt,
                evidence.reported_requests
            ),
            (800, 1000, 1)
        );
        handle_metadata(
            &json!({"usage": {"cacheReadInputTokens": 0}}),
            &model,
            &mut output,
            &mut receipt,
        );
        assert_eq!(output.usage.cache_read_evidence.unwrap().reported_read, 0);
    }
    #[test]
    fn read_before_input_is_recovered() {
        let model = Model::default();
        let mut output = AssistantMessage::default();
        let mut receipt = ReceiptState::default();
        handle_metadata(
            &json!({"usage": {"cacheReadInputTokens": 800}}),
            &model,
            &mut output,
            &mut receipt,
        );
        assert!(
            output
                .usage
                .cache_read_evidence
                .as_ref()
                .unwrap()
                .legacy_unknown
        );
        handle_metadata(
            &json!({"usage": {"inputTokens": 200}}),
            &model,
            &mut output,
            &mut receipt,
        );
        let evidence = output.usage.cache_read_evidence.unwrap();
        assert_eq!(
            (evidence.reported_read, evidence.reported_prompt),
            (800, 1000)
        );
    }
    #[test]
    fn public_wrapper_keeps_partial_receipt_unknown() {
        let model = Model::default();
        let mut output = AssistantMessage::default();
        let stream = AssistantMessageEventStream::new();
        let mut blocks = OpenBlocks::default();
        handle_stream_item(&model, &mut output, &stream, &mut blocks, &json!({"metadata": {"usage": {"inputTokens": 200, "cacheReadInputTokens": 800, "totalTokens": 1000}}})).unwrap();
        handle_stream_item(
            &model,
            &mut output,
            &stream,
            &mut blocks,
            &json!({"metadata": {"usage": {"outputTokens": 20}}}),
        )
        .unwrap();
        assert_eq!(
            (
                output.usage.input,
                output.usage.cache_read,
                output.usage.total_tokens
            ),
            (200, 800, 1000)
        );
        assert!(output.usage.cache_read_evidence.unwrap().legacy_unknown);
    }
}
