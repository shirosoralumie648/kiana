//! 在请求发送前应用缓存断点策略，同时统计载荷中已有的断点，防止重复插入。

use serde_json::{Map, Value, json};

use super::CacheSemantics;
use crate::types::{CacheRetention, Model, StreamOptions};
use crate::utils::text::{DYNAMIC_BOUNDARY, split_system_prompt};

tokio::task_local! {
    static SUPPRESS_POLICY_BREAKPOINTS: ();
}

/// Preserve the payload callback while keeping cache placement in the adapter.
/// The legacy session policy calls the public fallback inside this same callback.
pub(crate) async fn apply_payload(
    options: &StreamOptions,
    payload: Value,
    model: &Model,
    adapter_owns_breakpoints: bool,
) -> Option<Value> {
    let hook = options.apply_on_payload(payload, model);
    if adapter_owns_breakpoints || options.cache_retention == Some(CacheRetention::None) {
        SUPPRESS_POLICY_BREAKPOINTS.scope((), hook).await
    } else {
        hook.await
    }
}

pub(crate) fn count_payload_breakpoints(payload: &Value) -> usize {
    count_cache_breakpoints(payload)
        + ["messages", "system", "tools"]
            .into_iter()
            .filter_map(|key| payload.get(key))
            .map(count_cache_breakpoints)
            .sum::<usize>()
}

pub(crate) fn count_cache_breakpoints(value: &Value) -> usize {
    if let Some(blocks) = value.as_array() {
        return blocks.iter().map(count_cache_breakpoints).sum();
    }
    let mut count = usize::from(has_marker(value.as_object()));
    for child in [
        value.get("content").filter(|content| content.is_array()),
        value.get("function"),
    ] {
        count += child.map_or(0, count_cache_breakpoints);
    }
    // Follow inline tool definitions and protocol blocks only, never tool input or schemas.
    if value.get("type").and_then(Value::as_str) == Some("tool_addition")
        && let Some(definition) = value.get("tool").and_then(|tool| tool.get("definition"))
    {
        count += count_cache_breakpoints(definition);
    }
    count
}

/// Emit the stable prefix as a single cacheable block and leave the turn-local suffix unmarked.
pub(crate) fn explicit_cache_system_blocks(
    text: &str,
    cache_control: Option<&Value>,
) -> Vec<Value> {
    let (prefix, suffix) = split_system_prompt(text);
    let mut blocks = Vec::with_capacity(2);
    if !prefix.is_empty() {
        let mut block = json!({ "type": "text", "text": prefix });
        if let Some(cache_control) = cache_control {
            block["cache_control"] = cache_control.clone();
        }
        blocks.push(block);
    }
    if !suffix.is_empty() {
        blocks.push(json!({ "type": "text", "text": suffix }));
    }
    blocks
}

/// Add fallback breakpoints to a payload whose adapter does not own placement.
///
/// Existing markers consume the budget and retain all fields. Requests with adapter-managed
/// placement (including explicitly disabled caching) bypass fallback injection in the hook.
pub fn apply_cache_breakpoints(payload: &mut Value, semantics: CacheSemantics) -> usize {
    let CacheSemantics::ExplicitBreakpoints { max_breakpoints } = semantics else {
        return 0;
    };
    if SUPPRESS_POLICY_BREAKPOINTS.try_with(|()| ()).is_ok() {
        return 0;
    }
    let budget = if max_breakpoints == 0 {
        usize::MAX
    } else {
        max_breakpoints.saturating_sub(count_payload_breakpoints(payload))
    };
    if budget == 0 {
        return 0;
    }

    let mut added = payload
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .map_or(0, |messages| mark_messages(messages, budget));
    if added < budget
        && let Some(function) = payload
            .get_mut("tools")
            .and_then(Value::as_array_mut)
            .and_then(|tools| tools.last_mut())
            .filter(|tool| !has_marker(tool.as_object()))
            .and_then(|tool| tool.get_mut("function"))
            .and_then(Value::as_object_mut)
        && insert_marker(function)
    {
        added += 1;
    }
    added
}

const LOOKBACK_BLOCKS: usize = 20;

fn mark_messages(messages: &mut [Value], budget: usize) -> usize {
    let mut added = 0;
    let offsets = cumulative_block_offsets(messages);
    let conversation_block = |message: &Value| {
        !matches!(
            message.get("role").and_then(Value::as_str),
            Some("system" | "developer")
        ) && has_cacheable_content(message)
    };
    if let Some(primary) = messages.iter().rposition(conversation_block) {
        added += usize::from(mark_last_content_block(&mut messages[primary]));
        let target = offsets[primary].saturating_sub(LOOKBACK_BLOCKS);
        if added < budget
            && let Some(secondary) = (0..primary)
                .rev()
                .find(|&index| offsets[index] <= target && conversation_block(&messages[index]))
        {
            added += usize::from(mark_last_content_block(&mut messages[secondary]));
        }
    }
    if added < budget
        && let Some(system) = messages.iter_mut().find(|message| {
            matches!(
                message.get("role").and_then(Value::as_str),
                Some("system" | "developer")
            )
        })
    {
        if let Some(text) = system
            .get("content")
            .and_then(Value::as_str)
            .filter(|text| text.contains(DYNAMIC_BOUNDARY))
        {
            let cache_control = json!({ "type": "ephemeral" });
            let blocks = explicit_cache_system_blocks(text, Some(&cache_control));
            added += usize::from(
                blocks
                    .first()
                    .is_some_and(|block| has_marker(block.as_object())),
            );
            system["content"] = Value::Array(blocks);
        } else if system
            .get("content")
            .is_none_or(|content| count_cache_breakpoints(content) == 0)
        {
            added += usize::from(mark_last_content_block(system));
        }
    }
    added
}

fn cumulative_block_offsets(messages: &[Value]) -> Vec<usize> {
    let mut total = 0;
    messages
        .iter()
        .map(|message| {
            total += match message.get("content") {
                Some(Value::Array(blocks)) => blocks.len(),
                Some(Value::String(_)) => 1,
                _ => 0,
            };
            total += message
                .get("tool_calls")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if message.get("reasoning_content").is_some() {
                total += 1;
            }
            total
        })
        .collect()
}

fn non_empty_text(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

fn cacheable_content_block(block: &Value) -> bool {
    match block.get("type").and_then(Value::as_str) {
        Some("text") => block.get("text").is_some_and(non_empty_text),
        Some("image_url" | "image") => true,
        Some("tool_result") => block.get("content").is_some_and(|content| {
            non_empty_text(content) || content.as_array().is_some_and(|blocks| !blocks.is_empty())
        }),
        _ => false,
    }
}

fn has_cacheable_content(message: &Value) -> bool {
    match message.get("content") {
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(Value::Array(blocks)) => blocks.last().is_some_and(cacheable_content_block),
        _ => false,
    }
}

fn insert_marker(map: &mut Map<String, Value>) -> bool {
    if has_marker(Some(map)) {
        return false;
    }
    map.insert("cache_control".into(), json!({ "type": "ephemeral" }));
    true
}

fn has_marker(map: Option<&Map<String, Value>>) -> bool {
    map.and_then(|map| map.get("cache_control"))
        .is_some_and(|marker| !marker.is_null())
}

fn mark_last_content_block(message: &mut Value) -> bool {
    if !has_cacheable_content(message) {
        return false;
    }
    let content = &mut message["content"];
    if let Some(text) = content.as_str() {
        *content = json!([{
            "type": "text",
            "text": text,
            "cache_control": { "type": "ephemeral" }
        }]);
        return true;
    }
    content
        .as_array_mut()
        .and_then(|blocks| blocks.last_mut())
        .and_then(Value::as_object_mut)
        .is_some_and(insert_marker)
}

/// 该模型的 API 是否支持长 prompt 缓存保留（Anthropic `ttl:"1h"` /
/// OpenAI `prompt_cache_retention: "24h"` / Bedrock cachePoint `ttl:"1h"` /
/// kiana-messages `cacheRetention`）。
///
/// `anthropic-messages` 与 `openai-responses` / `openai-completions` 各自读
/// `supportsLongCacheRetention` 兼容开关；`bedrock-converse-stream` 在
/// `supports_prompt_caching` 为真时写 `cachePoint` 的 `ttl:"1h"`，`kiana-messages`
/// 在显式选项时写 `cacheRetention`，两者都支持长保留。`mistral-conversations`、
/// `google-generative-ai` 等没有该参数的 API 一律 `false`，避免把
/// `CacheRetention::Long` 变成请求体里的多余字段。
pub fn supports_long_cache_retention(model: &Model) -> bool {
    match model.api.as_str() {
        "anthropic-messages" => {
            crate::api::anthropic_messages::get_anthropic_compat(model)
                .supports_long_cache_retention
        }
        "openai-responses" => {
            crate::api::openai_responses::get_compat(model).supports_long_cache_retention
        }
        "openai-completions" => {
            crate::api::openai_completions::get_compat(model).supports_long_cache_retention
        }
        "bedrock-converse-stream" | "kiana-messages" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
