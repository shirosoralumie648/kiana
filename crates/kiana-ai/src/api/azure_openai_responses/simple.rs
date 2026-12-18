//! 把简化的推理级别和输出预算转换为 Azure Responses 的完整流式选项。

use super::*;
use crate::api::simple_options::build_base_options;
use crate::models::clamp_thinking_level;

/// `streamSimple`（导出）：缺鉴权时同步返回 `Err`。
///
/// 与 [`stream`] 不同，这个入口在调用线程先校验 API key：缺失或空串立即返回
/// `AiErrorKind::Auth` + `No API key for provider: <provider>`（TS 的同步 throw 契约）。
/// 之后把 [`SimpleStreamOptions`] 转成完整选项：`build_base_options` 负责 maxTokens 钳制
/// 与 sampling params，`reasoning` 先按模型能力 clamp 再映射为 `reasoning_effort`
/// （`off` → `None`），`tool_choice` 序列化成 JSON；序列化失败时该字段被静默丢弃。
pub fn stream_simple(
    model: &Model,
    context: &TranscriptContext,
    options: SimpleStreamOptions,
) -> Result<AssistantMessageEventStream, AiError> {
    if options.base.upstream_gateway.is_some() {
        return Err(unsupported_adapter_error("azure-openai-responses"));
    }
    let api_key = options
        .base
        .api_key
        .as_deref()
        .filter(|key| !key.is_empty())
        .ok_or_else(|| {
            AiError::new(
                AiErrorKind::Auth,
                format!("No API key for provider: {}", model.provider),
            )
        })?;
    let mut base = build_base_options(model, context, Some(&options), Some(api_key));
    base.extra = options.base.extra;
    // 先按模型支持的档位 clamp，再转成 API 档位；clamp 到 Off 时 reasoning_effort 为 None。
    let clamped_reasoning = options
        .reasoning
        .map(|level| clamp_thinking_level(model, to_model_thinking_level(level)));
    let reasoning_effort = clamped_reasoning.and_then(from_model_thinking_level);
    let tool_choice = options
        .tool_choice
        .and_then(|choice| serde_json::to_value(choice).ok());
    let mut provider_options = AzureOpenAIResponsesOptions::from_stream_options(base);
    if options.reasoning.is_some() {
        provider_options.reasoning_effort = reasoning_effort;
    }
    if tool_choice.is_some() {
        provider_options.tool_choice = tool_choice;
    }
    Ok(stream(model, context, provider_options))
}
