//! Responses request conversion options.
use super::{
    OpenAIResponsesCompat, OpenAIResponsesOptions, model_level_to_thinking_level,
    openai_client_api_key, stream_with_replay, to_model_thinking_level,
};
use crate::AiError;
use crate::api::openai_responses_shared::{
    ConvertResponsesMessagesOptions, ConvertResponsesToolsOptions,
};
use crate::api::simple_options::build_base_options;
use crate::event_stream::AssistantMessageEventStream;
use crate::models::clamp_thinking_level;
use crate::types::{
    Model, ModelThinkingLevel, SimpleStreamOptions, TranscriptContext, WebSearchReplay,
};
use indexmap::IndexMap;

pub(super) fn convert_options(
    compat: &OpenAIResponsesCompat,
    grammar: &IndexMap<String, String>,
    effort: Option<&str>,
) -> ConvertResponsesMessagesOptions {
    ConvertResponsesMessagesOptions {
        include_system_prompt: None,
        grammar_tool_input_properties: Some(grammar.clone()),
        supports_mid_convo_system_messages: Some(compat.supports_mid_convo_system_messages),
        supports_additional_tools: Some(compat.supports_additional_tools),
        supports_tool_search: Some(compat.supports_tool_search),
        tool_options: Some(ConvertResponsesToolsOptions {
            strict: None,
            supports_strict_mode: Some(compat.supports_strict_mode),
            supports_openai_grammar_tools: Some(compat.supports_openai_grammar_tools),
            tool_search_result: false,
        }),
        configuration_update_effort: effort.map(str::to_string),
    }
}

pub(super) fn stream_simple_impl(
    model: &Model,
    context: &TranscriptContext,
    options: SimpleStreamOptions,
    replay: Option<WebSearchReplay>,
) -> Result<AssistantMessageEventStream, AiError> {
    openai_client_api_key(&model.provider, &options.base)?;
    let mut base = build_base_options(
        model,
        context,
        Some(&options),
        options.base.api_key.as_deref(),
    );
    // build_base_options leaves extra empty. Preserve the raw value for request-time validation.
    for key in [
        "textVerbosity",
        "fastMode",
        "serviceTier",
        "webSearch",
        "webSearchMaxUses",
    ] {
        if let Some(value) = options.base.extra.get(key) {
            base.extra.insert(key.into(), value.clone());
        }
    }
    // 先按模型支持的档位 clamp；`Off` 表示关闭思考，映射为“不设置 reasoningEffort”。
    let clamped_reasoning = options
        .reasoning
        .map(|level| clamp_thinking_level(model, to_model_thinking_level(level)));
    let reasoning_effort = clamped_reasoning.and_then(|level| match level {
        ModelThinkingLevel::Off => None,
        other => Some(model_level_to_thinking_level(other)),
    });
    // 序列化失败会被静默降级为 `None`（请求里不出现 `tool_choice`），不向上报错。
    let tool_choice = options
        .tool_choice
        .and_then(|choice| serde_json::to_value(choice).ok());
    Ok(stream_with_replay(
        model,
        context,
        OpenAIResponsesOptions {
            reasoning_effort,
            tool_choice,
            ..OpenAIResponsesOptions::from_stream_options(base)
        },
        replay,
    ))
}
