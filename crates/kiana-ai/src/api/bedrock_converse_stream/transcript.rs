//! 把统一消息历史重建为 Bedrock 可接收的内容块，为服务不接受的空白文本补上占位内容。

use super::model::{
    is_anthropic_claude_model, supports_prompt_caching, supports_thinking_signature,
};
use crate::api::transform_messages::{
    NormalizeToolCallIdFn, split_error_tool_result_images, transform_messages_with,
};
use crate::error::{AiError, AiErrorKind};
use crate::types::{
    AssistantContentBlock, AssistantMessage, CacheRetention, Message, Model, ProviderEnv,
    TextContent, TranscriptContext, UserContent, UserContentBlock,
};
use crate::utils::sanitize_unicode::sanitize_surrogates;
use crate::utils::transcript::without_initial_system_message;
use base64::Engine as _;
use serde_json::{Map, Value};

/// `EMPTY_TEXT_PLACEHOLDER`。
///
/// 当用户文本、工具结果等内容被过滤成空时，用这个占位符保证请求里的每个 content
/// 数组至少有一个合法块（空文本块不会发送）。
pub const EMPTY_TEXT_PLACEHOLDER: &str = "<empty>";

// ---------------------------------------------------------------------------
// 请求构造
// ---------------------------------------------------------------------------

/// `createNonBlankTextBlock(text)`。
///
/// 先调用 [`sanitize_surrogates`]（对应 TS 的代理项清理步骤；对合法的 `&str` 是恒等
/// 变换，孤立代理项在解码阶段已按 U+FFFD 处理），再用 JS 语义的 `trim` 判断空白。
/// 返回 `None` 表示这个文本块应当整个丢弃，而不是发送空串。
fn create_non_blank_text_block(text: &str) -> Option<Value> {
    let sanitized = sanitize_surrogates(text);
    if kiana_json::js_string::js_trim(&sanitized).is_empty() {
        None
    } else {
        Some(crate::api::google_shared::object([(
            "text",
            Value::String(sanitized),
        )]))
    }
}

/// `createRequiredTextBlock(text)`。
///
/// 与 `create_non_blank_text_block` 相同，但空白文本不会被丢弃，而是替换成
/// [`EMPTY_TEXT_PLACEHOLDER`]。用于“必须有内容”的位置（如 user 消息的主体）。
fn create_required_text_block(text: &str) -> Value {
    create_non_blank_text_block(text).unwrap_or_else(|| {
        crate::api::google_shared::object([("text", Value::String(EMPTY_TEXT_PLACEHOLDER.into()))])
    })
}

/// `sanitizeBedrockDocument(value)`：递归过滤空属性名。
///
/// 回放历史工具调用时会得到不可控的 `input` 对象；空属性名会被过滤掉（测试锁定
/// “只对回放的 Bedrock 输入删除空属性名”这一行为），避免把空键发给服务端。
/// 返回的是新构造的 JSON 树，保留原有键序。
pub fn sanitize_bedrock_document(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(sanitize_bedrock_document).collect()),
        Value::Object(map) => {
            let mut result = Map::new();
            for (key, nested) in map {
                if key.is_empty() {
                    continue;
                }
                result.insert(key.clone(), sanitize_bedrock_document(nested));
            }
            Value::Object(result)
        }
        other => other.clone(),
    }
}

/// `createImageBlock(mimeType, data)`。
///
/// MIME 只接受四种 Bedrock ImageFormat（`image/jpg` 视作 jpeg）。`data` 是 base64：
/// 先解码做合法性校验，再按标准字母表重新编码，避免把非规范 base64 原样带给服务端。
///
/// 错误：未知 MIME 或非法 base64 都返回 [`AiErrorKind::Request`]。本函数只产生
/// `AiError`；[`build_command_input`](super::build_command_input) 也只向上传播它，真正转成
/// `BedrockFailure::Named("Error", ...)` 的是 `run_stream` 调用
/// [`build_command_input`](super::build_command_input) 处的 `map_err`。
fn create_image_block(mime_type: &str, data: &str) -> Result<Value, AiError> {
    let format = match mime_type {
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        other => {
            return Err(AiError::new(
                AiErrorKind::Request,
                format!("Unknown image type: {other}"),
            ));
        }
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|error| AiError::new(AiErrorKind::Request, error.to_string()))?;
    Ok(crate::api::google_shared::object([(
        "image",
        crate::api::google_shared::object([
            (
                "source",
                crate::api::google_shared::object([(
                    "bytes",
                    Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
                )]),
            ),
            ("format", Value::String(format.into())),
        ]),
    )]))
}

/// `convertToolResultContent(content)`。
///
/// 把工具结果的用户内容块转成 Bedrock `toolResult.content`：图片转 `image`，非空白文本
/// 转 `text`。结果为空时补一个 [`EMPTY_TEXT_PLACEHOLDER`] 文本块，保证数组非空
/// （Bedrock 要求 `toolResult.content` 非空）。
fn convert_tool_result_content(content: &[UserContentBlock]) -> Result<Vec<Value>, AiError> {
    let mut result = Vec::new();
    for block in content {
        match block {
            UserContentBlock::Image(image) => {
                result.push(create_image_block(&image.mime_type, &image.data)?);
            }
            UserContentBlock::Text(text) => {
                if let Some(text_block) = create_non_blank_text_block(&text.text) {
                    result.push(text_block);
                }
            }
        }
    }
    if result.is_empty() {
        result.push(crate::api::google_shared::object([(
            "text",
            Value::String(EMPTY_TEXT_PLACEHOLDER.into()),
        )]));
    }
    Ok(result)
}

/// `normalizeToolCallId(id)`。
///
/// 工具调用 id 的请求侧清洗：只保留 ASCII 字母数字与 `_`/`-`，其它字符逐个替换成
/// `_`，并截断到 64 个字符（TS 的同一规则）。只用于回放历史；流式响应的 id 原样保留。
fn normalize_tool_call_id(id: &str) -> String {
    let sanitized: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    sanitized.chars().take(64).collect()
}

/// `convertMessages(context, model, cacheRetention, env)`。
///
/// 把转录转成 ConverseStream 的 `messages` 数组。步骤：
///
/// 1. 去掉首条 system 消息（它由 [`build_command_input`](super::build_command_input) 单独放进 `system` 字段），
///    再用 `transform_messages_with` 做通用归一化；工具调用 id 用
///    `normalize_tool_call_id` 清洗。
/// 2. user 消息：文本/图片逐块转换，空白文本被丢弃，全空时补 [`EMPTY_TEXT_PLACEHOLDER`]。
/// 3. assistant 消息：文本、工具调用（`toolUse`）与思考内容；全空的消息被跳过。
///    Claude 的思考内容带签名时用 `reasoningContent.reasoningText`，否则降级为纯文本。
/// 4. toolResult：连续的多个工具结果合并成一条 user 消息；Claude 的
///    错误结果里的图片会被移到所有 `toolResult` 之后，因为 Claude 拒绝错误结果内的
///    非文本块。
/// 5. 末尾缓存点：满足条件时给最后一条 user 消息追加 `cachePoint`。
///
/// 不变量：返回的每个 `content` 数组都非空；工具调用的 `input` 已经过
/// [`sanitize_bedrock_document`] 过滤。
///
/// 错误：图片 MIME 或 base64 非法时返回 [`AiErrorKind::Request`]。
pub fn convert_messages(
    context: &TranscriptContext,
    model: &Model,
    cache_retention: CacheRetention,
    env: Option<&ProviderEnv>,
) -> Result<Vec<Value>, AiError> {
    let mut result: Vec<Value> = Vec::new();
    let normalize: &NormalizeToolCallIdFn =
        &|id: &str, _model: &Model, _message: &AssistantMessage| normalize_tool_call_id(id);
    // 首条 system 消息不进 messages（由 build_system_prompt 放进 system 字段）；
    // transform_messages_with 负责通用的工具调用配对归一化与 id 清洗。
    let transformed = transform_messages_with(
        &without_initial_system_message(&context.0.messages),
        model,
        Some(normalize),
    );

    let mut i = 0usize;
    while i < transformed.len() {
        let message = &transformed[i];
        match message {
            Message::User(user) => {
                let mut content: Vec<Value> = Vec::new();
                match &user.content {
                    UserContent::Text(text) => {
                        content.push(create_required_text_block(text));
                    }
                    UserContent::Blocks(blocks) => {
                        for block in blocks {
                            match block {
                                UserContentBlock::Text(text) => {
                                    if let Some(text_block) =
                                        create_non_blank_text_block(&text.text)
                                    {
                                        content.push(text_block);
                                    }
                                }
                                UserContentBlock::Image(image) => {
                                    content
                                        .push(create_image_block(&image.mime_type, &image.data)?);
                                }
                            }
                        }
                        if content.is_empty() {
                            content.push(crate::api::google_shared::object([(
                                "text",
                                Value::String(EMPTY_TEXT_PLACEHOLDER.into()),
                            )]));
                        }
                    }
                }
                result.push(crate::api::kiana_messages::json_object([
                    ("role", Value::String("user".into())),
                    ("content", Value::Array(content)),
                ]));
            }
            Message::Assistant(assistant) => {
                if assistant.content.is_empty() {
                    i += 1;
                    continue;
                }
                let content_blocks = convert_assistant_content(assistant, model);
                if content_blocks.is_empty() {
                    i += 1;
                    continue;
                }
                result.push(crate::api::kiana_messages::json_object([
                    ("role", Value::String("assistant".into())),
                    ("content", Value::Array(content_blocks)),
                ]));
            }
            // 连续的 toolResult 合并为一条 user 消息；j 停在第一个非 toolResult 上，
            // 循环末尾用 i = j - 1 跳过已消费的项（i 还会再 +1）。
            Message::ToolResult(_) => {
                let (message, j) = convert_tool_results(&transformed, i, model)?;
                i = j.saturating_sub(1);
                result.push(message);
            }
            Message::System(_) => {}
        }
        i += 1;
    }

    // 末尾缓存点。
    // 仅当显式要求缓存、模型支持、且最后一条是 user 消息时追加到其 content 末尾；
    // cachePoint 是 content 数组的成员，不是请求顶层字段。
    if cache_retention != CacheRetention::None
        && supports_prompt_caching(model, env)
        && !result.is_empty()
    {
        let last = result.len() - 1;
        if result[last].get("role").and_then(Value::as_str) == Some("user") {
            let cache_point = cache_point_value(cache_retention);
            if let Some(Value::Array(content)) = result[last].get_mut("content") {
                content.push(cache_point);
            }
        }
    }
    Ok(result)
}

fn convert_assistant_content(assistant: &AssistantMessage, model: &Model) -> Vec<Value> {
    let mut content_blocks: Vec<Value> = Vec::new();
    for block in &assistant.content {
        match block {
            AssistantContentBlock::Text(text) => {
                if let Some(text_block) = create_non_blank_text_block(&text.text) {
                    content_blocks.push(text_block);
                }
            }
            AssistantContentBlock::ToolCall(call) => {
                content_blocks.push(crate::api::google_shared::object([(
                    "toolUse",
                    crate::api::google_shared::object([
                        ("toolUseId", Value::String(call.id.clone())),
                        ("name", Value::String(call.name.clone())),
                        (
                            "input",
                            sanitize_bedrock_document(&Value::Object(
                                call.arguments
                                    .iter()
                                    .map(|(key, value)| (key.clone(), value.clone()))
                                    .collect(),
                            )),
                        ),
                    ]),
                )]));
            }
            AssistantContentBlock::Thinking(thinking) => {
                if thinking.redacted == Some(true) {
                    if let Some(bytes) =
                        decode_redacted_content(thinking.thinking_signature.as_deref())
                        && !bytes.is_empty()
                    {
                        content_blocks.push(crate::api::google_shared::object([(
                            "reasoningContent",
                            crate::api::google_shared::object([(
                                "redactedContent",
                                Value::String(
                                    base64::engine::general_purpose::STANDARD.encode(bytes),
                                ),
                            )]),
                        )]));
                    }
                    continue;
                }
                let text = sanitize_surrogates(&thinking.thinking);
                if kiana_json::js_string::js_trim(&text).is_empty() {
                    continue;
                }
                if supports_thinking_signature(model) {
                    match thinking
                        .thinking_signature
                        .as_deref()
                        .filter(|signature| !kiana_json::js_string::js_trim(signature).is_empty())
                    {
                        None => content_blocks.push(crate::api::google_shared::object([(
                            "text",
                            Value::String(text),
                        )])),
                        Some(signature) => {
                            content_blocks.push(crate::api::google_shared::object([(
                                "reasoningContent",
                                crate::api::google_shared::object([(
                                    "reasoningText",
                                    crate::api::google_shared::object([
                                        ("text", Value::String(text)),
                                        ("signature", Value::String(signature.to_string())),
                                    ]),
                                )]),
                            )]))
                        }
                    }
                } else {
                    content_blocks.push(crate::api::google_shared::object([(
                        "reasoningContent",
                        crate::api::google_shared::object([(
                            "reasoningText",
                            crate::api::google_shared::object([("text", Value::String(text))]),
                        )]),
                    )]));
                }
            }
            _ => {}
        }
    }
    content_blocks
}

fn convert_tool_results(
    transformed: &[Message],
    i: usize,
    model: &Model,
) -> Result<(Value, usize), AiError> {
    let mut tool_results: Vec<Value> = Vec::new();
    let mut error_images: Vec<Value> = Vec::new();
    let mut j = i;
    while j < transformed.len() {
        let Message::ToolResult(tool_msg) = &transformed[j] else {
            break;
        };
        // Claude 拒绝错误工具结果里的图片：拆分出来，稍后放到 toolResult 之后。
        let split = if is_anthropic_claude_model(model) {
            split_error_tool_result_images(tool_msg)
        } else {
            None
        };
        let split_content: Vec<UserContentBlock> = match &split {
            Some(split) => split
                .content
                .iter()
                .map(|text| {
                    UserContentBlock::Text(TextContent {
                        kind_text: crate::types::TextKind::Text,
                        text: text.text.clone(),
                        text_signature: None,
                    })
                })
                .collect(),
            None => tool_msg.content.clone(),
        };
        tool_results.push(crate::api::google_shared::object([(
            "toolResult",
            crate::api::google_shared::object([
                ("toolUseId", Value::String(tool_msg.tool_call_id.clone())),
                (
                    "content",
                    Value::Array(convert_tool_result_content(&split_content)?),
                ),
                (
                    "status",
                    Value::String(if tool_msg.is_error {
                        "error".into()
                    } else {
                        "success".into()
                    }),
                ),
            ]),
        )]));
        if let Some(split) = split {
            error_images.push(crate::api::google_shared::object([(
                "text",
                Value::String(split.caption.clone()),
            )]));
            for (number, image) in split.images.iter().enumerate() {
                if split.images.len() > 1 {
                    error_images.push(crate::api::google_shared::object([(
                        "text",
                        Value::String(format!("[Error image {}]", number + 1)),
                    )]));
                }
                error_images.push(create_image_block(&image.mime_type, &image.data)?);
            }
        }
        j += 1;
    }
    let mut content = tool_results;
    content.extend(error_images);
    let message = crate::api::kiana_messages::json_object([
        ("role", Value::String("user".into())),
        ("content", Value::Array(content)),
    ]);
    Ok((message, j))
}

/// 构造一个 `cachePoint` 内容块。
///
/// `type` 固定为 `"default"`；[`CacheRetention::Long`] 额外写 `"ttl": "1h"`，
/// Short 则省略 ttl，交给服务端默认值。
fn cache_point_value(cache_retention: CacheRetention) -> Value {
    let mut point = Map::new();
    point.insert("type".into(), Value::String("default".into()));
    if cache_retention == CacheRetention::Long {
        point.insert("ttl".into(), Value::String("1h".into()));
    }
    crate::api::google_shared::object([("cachePoint", Value::Object(point))])
}

/// `buildSystemPrompt(systemPrompt, model, cacheRetention, env)`。
///
/// 返回 `system` 字段的内容块数组：一个文本块，外加可选的 `cachePoint`。
/// `system_prompt` 为 `None` 或空串时返回 `None`（请求里不出现 `system` 字段）。
/// 文本先经 [`sanitize_surrogates`]（对应 TS 的清理步骤；对合法 `&str` 是恒等变换）。
pub fn build_system_prompt(
    system_prompt: Option<&str>,
    model: &Model,
    cache_retention: CacheRetention,
    env: Option<&ProviderEnv>,
) -> Option<Vec<Value>> {
    let system_prompt = system_prompt.filter(|text| !text.is_empty())?;
    let mut blocks = vec![crate::api::google_shared::object([(
        "text",
        Value::String(sanitize_surrogates(system_prompt)),
    )])];
    if cache_retention != CacheRetention::None && supports_prompt_caching(model, env) {
        blocks.push(cache_point_value(cache_retention));
    }
    Some(blocks)
}

/// `decodeRedactedContent(signature)`。
///
/// 回放历史时把 `thinking_signature` 里的 base64 解回字节；空串或非法 base64 返回
/// `None`（对应 TS 用 try/catch 吞掉 `atob` 的错误）。
fn decode_redacted_content(signature: Option<&str>) -> Option<Vec<u8>> {
    let signature = signature.filter(|signature| !signature.is_empty())?;
    base64::engine::general_purpose::STANDARD
        .decode(signature)
        .ok()
}
