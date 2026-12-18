//! 将对话上下文、工具选择和推理参数组装成 Bedrock Converse 请求体。

use super::model::{
    build_reasoning_fields, is_anthropic_claude_model, uses_claude_thinking_budget,
};
use super::options::BedrockOptions;
use super::transcript::{build_system_prompt, convert_messages};
use crate::api::constrained_sampling::{
    get_json_schema_tool_parameters, resolve_json_schema_strict_sampling,
};
use crate::api::simple_options::clamp_max_tokens_to_context;
use crate::error::AiError;
use crate::types::{CacheRetention, Model, Tool, TranscriptContext};
use crate::utils::text::get_system_message_text;
use crate::utils::transcript::get_initial_system_message;
use serde_json::{Map, Value};

/// `convertToolConfig(tools, toolChoice, supportsStrictMode)`。
///
/// 返回 `toolConfig`（`{ tools, toolChoice? }`），或 `None` 表示请求里不出现该字段。
/// 两种情况返回 `None`：工具列表为空，或 `toolChoice == "none"`（此时连工具定义也
/// 一起省掉，与 TS 语义一致）。
///
/// 每个工具都经 `constrained_sampling` 解析 strict 采样：`strict` 只有在解析结果
/// **恰好为** `Some(true)` 时才写进 `toolSpec`（`false`/`None` 都不写，避免改变服务端
/// 默认行为）。`toolChoice` 的对象形状是 Bedrock 的：`"auto"`/`"any"` 映射成
/// `{auto:{}}`/`{any:{}}`，`{type:"tool",name}` 映射成 `{tool:{name}}`。
///
/// 错误：JSON schema 无法生成时向上传播 [`AiError`]。
pub fn convert_tool_config(
    tools: Option<&[Tool]>,
    tool_choice: Option<&Value>,
    supports_strict_mode: bool,
) -> Result<Option<Value>, AiError> {
    let Some(tools) = tools.filter(|tools| !tools.is_empty()) else {
        return Ok(None);
    };
    if matches!(tool_choice, Some(Value::String(choice)) if choice == "none") {
        return Ok(None);
    }
    let mut bedrock_tools = Vec::with_capacity(tools.len());
    for tool in tools {
        let strict = resolve_json_schema_strict_sampling(tool, supports_strict_mode, None)?;
        let parameters = get_json_schema_tool_parameters(tool, strict)?;
        let mut tool_spec = Map::new();
        tool_spec.insert("name".into(), Value::String(tool.name.clone()));
        tool_spec.insert(
            "description".into(),
            Value::String(tool.description.clone()),
        );
        tool_spec.insert(
            "inputSchema".into(),
            crate::api::google_shared::object([("json", parameters)]),
        );
        // 只有明确 true 才写 strict；None/false 都省略，保持服务端默认。
        if strict == Some(true) {
            tool_spec.insert("strict".into(), Value::Bool(true));
        }
        bedrock_tools.push(crate::api::google_shared::object([(
            "toolSpec",
            Value::Object(tool_spec),
        )]));
    }

    let bedrock_tool_choice = match tool_choice {
        Some(Value::String(choice)) if choice == "auto" => Some(crate::api::google_shared::object(
            [("auto", crate::api::google_shared::object([]))],
        )),
        Some(Value::String(choice)) if choice == "any" => Some(crate::api::google_shared::object(
            [("any", crate::api::google_shared::object([]))],
        )),
        Some(Value::Object(object))
            if object.get("type").and_then(Value::as_str) == Some("tool") =>
        {
            let name = object.get("name").and_then(Value::as_str).unwrap_or("");
            Some(crate::api::google_shared::object([(
                "tool",
                crate::api::google_shared::object([("name", Value::String(name.into()))]),
            )]))
        }
        _ => None,
    };

    let mut config = Map::new();
    config.insert("tools".into(), Value::Array(bedrock_tools));
    if let Some(choice) = bedrock_tool_choice {
        config.insert("toolChoice".into(), choice);
    }
    Ok(Some(Value::Object(config)))
}

/// `buildCommandInput(model, context, cacheRetention, options)`。
///
/// 组装 ConverseStream 的完整命令输入（此时还是 JSON，尚未变成 HTTP 请求）：
///
/// - `modelId`：原样用 `model.id`；真正发送前由 `build_http_request` 从 body 删除并
///   编进 URL（SDK 的 `httpLabel` 语义），但 `on_payload` 可以在那之前改写它。
/// - `messages` / `system`：分别来自 [`convert_messages`] 与 [`build_system_prompt`]；
///   system 只取转录里的**首条** system 消息，中途 system 消息已由
///   `collapse_system_messages` 折叠。
/// - `inferenceConfig`：总是存在（即使为空对象）。`maxTokens` 优先用调用方设置，
///   未设置时只有 Claude 回落到 `model.max_tokens`；`temperature` 若无法表示为 JSON
///   数字（NaN/Inf）则写成 `null`，与 JS 的 `JSON.stringify` 一致。
/// - `toolConfig`：当前轮次按名称排序的工具，转换见
///   [`convert_tool_config`]。
/// - `additionalModelRequestFields` / `requestMetadata`：按需附加。
///
/// 错误：来自消息/工具转换（未知图片 MIME、非法 base64、JSON schema 生成失败）。
pub fn build_command_input(
    model: &Model,
    context: &TranscriptContext,
    cache_retention: CacheRetention,
    options: &BedrockOptions,
    supports_strict_mode: bool,
) -> Result<Value, AiError> {
    // maxTokens 回落到模型上限只适用于 Claude；其它模型缺省时交给服务端默认值。
    let inference_max_tokens = options.base.max_tokens.or_else(|| {
        if is_anthropic_claude_model(model) {
            model.max_tokens
        } else {
            None
        }
    });
    let inference_max_tokens = inference_max_tokens.map(|tokens| {
        if options.reasoning.is_some() && uses_claude_thinking_budget(model) {
            let tokens = model
                .max_tokens
                .map_or(tokens, |maximum| tokens.min(maximum));
            clamp_max_tokens_to_context(model, context, tokens)
        } else {
            tokens
        }
    });
    let initial_system_message = get_initial_system_message(&context.0.messages);
    let initial_system_prompt = initial_system_message.map(get_system_message_text);

    let mut root = Map::new();
    root.insert("modelId".into(), Value::String(model.id.clone()));
    root.insert(
        "messages".into(),
        Value::Array(convert_messages(
            context,
            model,
            cache_retention,
            options.base.env.as_ref(),
        )?),
    );
    if let Some(system) = build_system_prompt(
        initial_system_prompt.as_deref(),
        model,
        cache_retention,
        options.base.env.as_ref(),
    ) {
        root.insert("system".into(), Value::Array(system));
    }
    let mut inference_config = Map::new();
    if let Some(max_tokens) = inference_max_tokens {
        inference_config.insert("maxTokens".into(), Value::from(max_tokens));
    }
    if let Some(temperature) = options.base.temperature {
        // NaN/Infinity 无法表示成 JSON 数字，写成 null（JS JSON.stringify 的行为）。
        inference_config.insert(
            "temperature".into(),
            serde_json::Number::from_f64(temperature)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        );
    }
    root.insert("inferenceConfig".into(), Value::Object(inference_config));
    // 工具定义随当前轮次变化：历史消息里可能有已经不再提供的工具。
    let current_tools = crate::cache_engineering::tools_for_request(&context.0.messages);
    if let Some(tool_config) = convert_tool_config(
        Some(&current_tools),
        options.tool_choice.as_ref(),
        supports_strict_mode,
    )? {
        root.insert("toolConfig".into(), tool_config);
    }
    if let Some(fields) = build_reasoning_fields(model, options, inference_max_tokens) {
        root.insert("additionalModelRequestFields".into(), fields);
    }
    if let Some(metadata) = &options.request_metadata {
        root.insert(
            "requestMetadata".into(),
            Value::Object(
                metadata
                    .iter()
                    .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                    .collect(),
            ),
        );
    }
    root.extend(crate::api::body_extensions::fields(model, &options.base));
    Ok(Value::Object(root))
}
