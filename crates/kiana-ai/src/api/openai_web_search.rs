//! OpenAI Responses 服务端联网搜索工具声明。
//!
//! 调用方显式开启 `webSearch`、当前是 OpenAI 官方 provider 且本地没有 `web_search`
//! 工具时，在顶层 `tools` 追加 `{"type":"web_search"}`。已有本地搜索工具时不追加，
//! 保证同一请求只暴露一个搜索工具。

use serde_json::{Map, Value};

use crate::types::{JsonObject, Model, TranscriptContext};
use crate::utils::transcript::TranscriptToolSupport;

pub(super) fn append_changes_search(
    messages: &mut Vec<Value>,
    model: &Model,
    context: &TranscriptContext,
    options: &crate::types::StreamOptions,
    support: TranscriptToolSupport,
    replay: Option<&crate::types::WebSearchReplay>,
) -> Result<(), Box<crate::AiError>> {
    if support != TranscriptToolSupport::Changes && replay.is_some() {
        return Err(Box::new(crate::AiError::new(
            crate::AiErrorKind::Unsupported,
            "Cannot change OpenAI web search tool encoding within this transcript.",
        )));
    }
    if support == TranscriptToolSupport::Changes
        && changes_search_enabled(model, context, options, replay)?
    {
        let mut tool = Map::new();
        tool.insert("type".into(), Value::String("web_search".into()));
        let mut declaration = Map::new();
        declaration.insert("type".into(), Value::String("additional_tools".into()));
        declaration.insert("role".into(), Value::String("developer".into()));
        declaration.insert("tools".into(), Value::Array(vec![Value::Object(tool)]));
        messages.insert(0, Value::Object(declaration));
    }
    Ok(())
}

/// Return whether an explicitly authorised Changes request can replay the
/// declaration without altering earlier transcript items.
pub(super) fn changes_search_enabled(
    model: &Model,
    context: &TranscriptContext,
    options: &crate::types::StreamOptions,
    replay: Option<&crate::types::WebSearchReplay>,
) -> Result<bool, Box<crate::AiError>> {
    use crate::types::Message;
    use crate::{AiError, AiErrorKind};

    let enabled = model.provider == "openai"
        && options.extra.get("webSearch").and_then(Value::as_bool) == Some(true);
    if replay.is_some() && !enabled {
        return Err(Box::new(AiError::new(
            AiErrorKind::Unsupported,
            "Cannot revoke OpenAI web search within this transcript; start a new conversation to continue without it.",
        )));
    }
    if !enabled {
        return Ok(false);
    }
    let local = crate::cache_engineering::tools_for_request(&context.0.messages)
        .iter()
        .any(|tool| tool.name == "web_search");
    if local && replay.is_none() {
        return Ok(false);
    }
    // Responses does not currently enforce this per-search limit. Do not silently
    // turn a bounded request into an unbounded server-side search.
    if options.extra.contains_key("webSearchMaxUses") {
        return Err(Box::new(AiError::new(
            AiErrorKind::Unsupported,
            "OpenAI Responses web search cannot enforce webSearchMaxUses.",
        )));
    }
    let local_ever_declared = context.0.messages.iter().any(|message| {
        matches!(message, Message::System(system) if system.tools_added.as_ref()
            .is_some_and(|tools| tools.iter().any(|tool| tool.name == "web_search")))
    });
    if local || local_ever_declared {
        return Err(Box::new(AiError::new(
            AiErrorKind::Unsupported,
            "Cannot add local web search after server web search in this transcript; start a new conversation.",
        )));
    }
    if let Some(replay) = replay {
        let mut previous = replay.messages.lock().map_err(|_| {
            Box::new(AiError::new(
                AiErrorKind::Request,
                "OpenAI web search replay is unavailable.",
            ))
        })?;
        if replay.model_id != model.id
            || replay.provider != model.provider
            || replay.api != model.api
            || !context.0.messages.starts_with(previous.as_slice())
        {
            return Err(Box::new(AiError::new(
                AiErrorKind::Request,
                "OpenAI web search replay does not match the first request transcript.",
            )));
        }
        *previous = context.0.messages.clone();
    } else if context
        .0
        .messages
        .iter()
        .any(|message| matches!(message, Message::Assistant(_)))
    {
        return Err(Box::new(AiError::new(
            AiErrorKind::Unsupported,
            "Cannot determine when OpenAI web search was enabled; supply the first request replay or start a new conversation.",
        )));
    }
    Ok(true)
}

/// 按需向 Responses 顶层工具列表追加服务端联网搜索工具。
pub(super) fn append_server_web_search(
    request_tools: &mut Vec<Value>,
    model: &Model,
    context: &TranscriptContext,
    extra: &JsonObject,
    tool_support: TranscriptToolSupport,
) -> Result<(), Box<crate::AiError>> {
    let enabled = model.provider == "openai"
        && extra.get("webSearch").and_then(Value::as_bool) == Some(true)
        // Changes 级别下顶层 tools 必须为空（工具都走 input 的 additional_tools），
        // 不在顶层追加服务端搜索工具，避免破坏该协议约定。
        && tool_support != TranscriptToolSupport::Changes
        && !crate::cache_engineering::tools_for_request(&context.0.messages)
            .iter()
            .any(|tool| tool.name == "web_search");
    if !enabled {
        return Ok(());
    }
    if extra.contains_key("webSearchMaxUses") {
        return Err(Box::new(crate::AiError::new(
            crate::AiErrorKind::Unsupported,
            "OpenAI Responses web search cannot enforce webSearchMaxUses.",
        )));
    }
    let mut item = Map::new();
    item.insert("type".into(), Value::String("web_search".into()));
    request_tools.push(Value::Object(item));
    Ok(())
}

#[cfg(test)]
#[path = "openai_web_search_tests.rs"]
mod tests;
