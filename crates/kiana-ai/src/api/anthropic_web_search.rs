//! Anthropic Messages 服务端联网搜索的辅助逻辑。
//!
//! 主适配器 `anthropic_messages` 只保留 SSE 主循环与协议转换；这里集中处理
//! `web_search_20250305` 工具声明、`server_tool_use` / `web_search_tool_result` /
//! `citations_delta` 的解析、历史回放，以及 `pause_turn` 自动续跑和跨轮 usage 累加。
//!
//! # 关键约束
//!
//! - 服务端搜索只在 `webSearch: true` 且请求里没有本地 `web_search` 工具时追加，保证同一
//!   请求只暴露一个搜索工具。
//! - `pause_turn` 续跑只把本轮新增内容作为 assistant 消息追加回上下文，避免重复已有内容；
//!   本轮含本地工具调用时停下来交给外层执行工具。

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::event_stream::AssistantMessageEventStream;
use crate::models::calculate_cost;
use crate::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, Citation, CitationKind,
    JsonObject, Message, Model, ServerToolUse, ServerToolUseKind, StopReason, TranscriptContext,
    Usage, WebSearchToolResult, WebSearchToolResultKind,
};

use super::anthropic_messages::{
    AnthropicOptions, OpenBlock, non_null, obj, str_of, token_count, u64_field,
};

/// Anthropic 服务端联网搜索默认最多执行次数（与 `web.search.maxUses` 默认值一致）。
pub(super) const DEFAULT_WEB_SEARCH_MAX_USES: u64 = 8;
/// `pause_turn` 自动续跑次数上限；达到后按最终 stop reason 收尾，避免无限续跑。
pub(super) const MAX_PAUSE_TURN_CONTINUATIONS: usize = 8;

/// 把 `StreamOptions.extra` 里的服务端搜索开关与次数透传给 `AnthropicOptions.base.extra`。
pub(super) fn forward_stream_extra(extra: &mut JsonObject, source: &JsonObject) {
    for key in ["webSearch", "webSearchMaxUses"] {
        if let Some(value) = source.get(key) {
            extra.insert(key.into(), value.clone());
        }
    }
}

/// 构造 Anthropic 服务端联网搜索工具声明。
///
/// 只在 Anthropic 官方 provider 且调用方显式开启 `webSearch` 时启用；当前工具列表里已经
/// 有本地 `web_search` 工具时不追加，保证同一请求只暴露一个搜索工具。`max_uses` 取
/// `webSearchMaxUses`，缺省或为 0 时回落到 8。
pub(super) fn server_web_search_tool(
    model: &Model,
    context: &TranscriptContext,
    options: &AnthropicOptions,
) -> Option<Value> {
    if model.provider != "anthropic" {
        return None;
    }
    if options.base.extra.get("webSearch").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let has_local_web_search = crate::cache_engineering::tools_for_request(&context.0.messages)
        .iter()
        .any(|tool| tool.name == "web_search");
    if has_local_web_search {
        return None;
    }
    let max_uses = options
        .base
        .extra
        .get("webSearchMaxUses")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_WEB_SEARCH_MAX_USES);
    Some(json!({
        "type": "web_search_20250305",
        "name": "web_search",
        "max_uses": max_uses,
    }))
}

/// 从 Anthropic usage 对象里读取服务端联网搜索次数（`server_tool_use.web_search_requests`）。
fn server_tool_use_web_search_requests(usage: &Value) -> u32 {
    obj(usage, "server_tool_use")
        .and_then(|server_tool_use| obj(server_tool_use, "web_search_requests"))
        .and_then(Value::as_u64)
        .map(|value| value.min(u32::MAX as u64) as u32)
        .unwrap_or(0)
}

/// 处理 `server_tool_use` 与 `web_search_tool_result` 块的开始事件。
pub(super) fn start_extra_block(
    kind: &str,
    index: i64,
    content_block: &Value,
    output: &mut AssistantMessage,
    open_blocks: &mut HashMap<i64, OpenBlock>,
) {
    match kind {
        "server_tool_use" => {
            let input = match obj(content_block, "input") {
                Some(Value::Object(map)) => map
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
                _ => JsonObject::new(),
            };
            output
                .content
                .push(AssistantContentBlock::ServerToolUse(ServerToolUse {
                    kind: ServerToolUseKind::ServerToolUse,
                    id: str_of(content_block, "id").unwrap_or_default().to_string(),
                    name: str_of(content_block, "name")
                        .unwrap_or_default()
                        .to_string(),
                    input,
                }));
            let content_index = output.content.len() - 1;
            open_blocks.insert(
                index,
                OpenBlock {
                    content_index,
                    arguments: Some(crate::utils::streaming_json::ToolCallArgumentsStream::new()),
                },
            );
        }
        "web_search_tool_result" => {
            let content = obj(content_block, "content")
                .cloned()
                .unwrap_or(Value::Null);
            let is_error = obj(content_block, "is_error")
                .and_then(Value::as_bool)
                .or_else(|| {
                    (obj(&content, "type").and_then(Value::as_str)
                        == Some("web_search_tool_result_error"))
                    .then_some(true)
                });
            output
                .content
                .push(AssistantContentBlock::WebSearchToolResult(
                    WebSearchToolResult {
                        kind: WebSearchToolResultKind::WebSearchToolResult,
                        tool_use_id: str_of(content_block, "tool_use_id")
                            .unwrap_or_default()
                            .to_string(),
                        content,
                        is_error,
                    },
                ));
            let content_index = output.content.len() - 1;
            open_blocks.insert(
                index,
                OpenBlock {
                    content_index,
                    arguments: None,
                },
            );
        }
        _ => {}
    }
}

/// 处理 `input_json_delta`：本地 `tool_use` 解析参数并推 delta 事件，服务端工具只更新
/// `input`，不推本地工具事件。
pub(super) fn apply_input_json_delta(
    partial_json: &str,
    open: &mut OpenBlock,
    output: &mut AssistantMessage,
    stream: &AssistantMessageEventStream,
) {
    let content_index = open.content_index;
    if let Some(arguments) = open.arguments.as_mut() {
        match output.content.get_mut(content_index) {
            Some(AssistantContentBlock::ToolCall(block)) => {
                block.arguments = arguments.append(partial_json);
                let _ = stream.push(AssistantMessageEvent::ToolCallDelta {
                    content_index,
                    delta: partial_json.to_string(),
                    partial: Box::new(output.clone()),
                });
            }
            Some(AssistantContentBlock::ServerToolUse(block)) => {
                block.input = arguments.append(partial_json);
            }
            _ => {}
        }
    }
}

/// 处理 `citations_delta`：单独追加成 [`Citation`] 块，保留原始下标与密文。
pub(super) fn apply_citations_delta(delta: &Value, output: &mut AssistantMessage) {
    let Some(citation) = obj(delta, "citation") else {
        return;
    };
    let kind = match str_of(citation, "type") {
        Some("url_citation") => CitationKind::UrlCitation,
        _ => CitationKind::WebSearchResultLocation,
    };
    output
        .content
        .push(AssistantContentBlock::Citation(Citation {
            kind,
            url: str_of(citation, "url").unwrap_or_default().to_string(),
            title: str_of(citation, "title").map(str::to_string),
            cited_text: str_of(citation, "cited_text").map(str::to_string),
            encrypted_index: str_of(citation, "encrypted_index").map(str::to_string),
            start_index: obj(citation, "start_index").and_then(Value::as_u64),
            end_index: obj(citation, "end_index").and_then(Value::as_u64),
        }));
}

/// 处理 `content_block_stop`：推文本/思考/工具结束事件，并最终确定工具参数对象。
pub(super) fn finish_content_block(
    open: OpenBlock,
    output: &mut AssistantMessage,
    stream: &AssistantMessageEventStream,
) {
    let content_index = open.content_index;
    match output.content.get_mut(content_index) {
        Some(AssistantContentBlock::Text(block)) => {
            let content = block.text.clone();
            let _ = stream.push(AssistantMessageEvent::TextEnd {
                content_index,
                content,
                partial: Box::new(output.clone()),
            });
        }
        Some(AssistantContentBlock::Thinking(block)) => {
            let content = block.thinking.clone();
            let _ = stream.push(AssistantMessageEvent::ThinkingEnd {
                content_index,
                content,
                partial: Box::new(output.clone()),
            });
        }
        Some(AssistantContentBlock::ToolCall(block)) => {
            if let Some(arguments) = open.arguments {
                let finish = arguments.finish();
                block.arguments = finish.arguments;
                block.arguments_error = finish.arguments_error;
                let tool_call = block.clone();
                let _ = stream.push(AssistantMessageEvent::ToolCallEnd {
                    content_index,
                    tool_call,
                    partial: Box::new(output.clone()),
                });
            }
        }
        Some(AssistantContentBlock::ServerToolUse(block)) => {
            if let Some(arguments) = open.arguments {
                let finished = arguments.finish().arguments;
                // start 里可能已经带了完整 input；没有收到 delta 时不要用空对象覆盖。
                if !finished.is_empty() || block.input.is_empty() {
                    block.input = finished;
                }
            }
        }
        _ => {}
    }
}

/// 把 assistant 历史里的服务端搜索块转回 Anthropic 请求格式；引用与 OpenAI 搜索条目
/// 不需要回放。
pub(super) fn convert_assistant_search_block(block: &AssistantContentBlock) -> Option<Value> {
    match block {
        AssistantContentBlock::ServerToolUse(tool) => {
            let mut item = Map::new();
            item.insert("type".into(), Value::String("server_tool_use".into()));
            item.insert("id".into(), Value::String(tool.id.clone()));
            item.insert("name".into(), Value::String(tool.name.clone()));
            item.insert(
                "input".into(),
                Value::Object(
                    tool.input
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                ),
            );
            Some(Value::Object(item))
        }
        AssistantContentBlock::WebSearchToolResult(result) => {
            let mut item = Map::new();
            item.insert(
                "type".into(),
                Value::String("web_search_tool_result".into()),
            );
            item.insert(
                "tool_use_id".into(),
                Value::String(result.tool_use_id.clone()),
            );
            item.insert("content".into(), result.content.clone());
            if let Some(is_error) = result.is_error {
                item.insert("is_error".into(), Value::Bool(is_error));
            }
            Some(Value::Object(item))
        }
        _ => None,
    }
}

/// 跨轮 `pause_turn` 续跑状态：记录每轮开始时的输出长度与用量，并把每轮用量累加进总用量。
#[derive(Default)]
pub(super) struct WebSearchRound {
    start_content_len: usize,
    base_usage: Usage,
    web_search_requests: u32,
    cache_read_reported: bool,
    input_reported: bool,
    continuations: usize,
}

impl WebSearchRound {
    /// 是否是 `pause_turn` 续跑后的后续轮次（首轮才推 `Start` 事件）。
    pub(super) fn is_first_round(&self) -> bool {
        self.continuations == 0
    }

    /// 本轮开始时已有的内容块数量，用来区分本轮新增内容与历史内容。
    pub(super) fn round_start_content_len(&self) -> usize {
        self.start_content_len
    }

    /// 开始新一轮请求前记录基线。
    pub(super) fn begin_round(&mut self, output: &AssistantMessage) {
        self.start_content_len = output.content.len();
        self.base_usage = output.usage.clone();
        self.web_search_requests = 0;
        self.cache_read_reported = false;
        self.input_reported = false;
    }

    /// `message_start` 的 usage：字段缺失时按 0 计入本轮，再叠加到基线用量上。
    pub(super) fn apply_message_start_usage(
        &mut self,
        usage: &Value,
        output: &mut AssistantMessage,
        usage_model: &Model,
    ) {
        self.input_reported = obj(usage, "input_tokens")
            .and_then(crate::api::usage_token_count)
            .is_some();
        self.cache_read_reported = obj(usage, "cache_read_input_tokens")
            .and_then(crate::api::usage_token_count)
            .is_some();
        output.usage.input = self.base_usage.input + token_count(obj(usage, "input_tokens"));
        output.usage.output = self.base_usage.output + token_count(obj(usage, "output_tokens"));
        output.usage.cache_read =
            self.base_usage.cache_read + token_count(obj(usage, "cache_read_input_tokens"));
        output.usage.cache_write =
            self.base_usage.cache_write + token_count(obj(usage, "cache_creation_input_tokens"));
        output.usage.cache_write1h =
            Some(
                self.base_usage.cache_write1h.unwrap_or(0)
                    + token_count(obj(usage, "cache_creation").and_then(|cache_creation| {
                        obj(cache_creation, "ephemeral_1h_input_tokens")
                    })),
            );
        self.web_search_requests = self
            .web_search_requests
            .max(server_tool_use_web_search_requests(usage));
        output.usage.web_search_requests = self
            .base_usage
            .web_search_requests
            .saturating_add(self.web_search_requests);
        self.recalculate_usage(output, usage_model);
    }

    /// `message_delta` 的 usage：只覆盖出现且非 null 的字段，随后重算总量与费用。
    pub(super) fn apply_message_delta_usage(
        &mut self,
        usage: Option<&Value>,
        output: &mut AssistantMessage,
        usage_model: &Model,
    ) {
        if let Some(usage) = usage {
            if let Some(value) = obj(usage, "input_tokens")
                .filter(|value| crate::api::usage_token_count(value).is_some())
            {
                self.input_reported = true;
                output.usage.input = self.base_usage.input + token_count(Some(value));
            }
            if let Some(value) = non_null(obj(usage, "output_tokens")) {
                output.usage.output = self.base_usage.output + token_count(Some(value));
            }
            if let Some(value) = obj(usage, "cache_read_input_tokens")
                .filter(|value| crate::api::usage_token_count(value).is_some())
            {
                self.cache_read_reported = true;
                output.usage.cache_read = self.base_usage.cache_read + token_count(Some(value));
            }
            if let Some(value) = non_null(obj(usage, "cache_creation_input_tokens")) {
                output.usage.cache_write = self.base_usage.cache_write + token_count(Some(value));
            }
            if let Some(value) = obj(usage, "cache_creation").and_then(|cache_creation| {
                non_null(obj(cache_creation, "ephemeral_1h_input_tokens"))
            }) {
                output.usage.cache_write1h =
                    Some(self.base_usage.cache_write1h.unwrap_or(0) + token_count(Some(value)));
            }
            if let Some(value) = obj(usage, "output_tokens_details")
                .and_then(|details| non_null(obj(details, "thinking_tokens")))
            {
                output.usage.reasoning =
                    Some(self.base_usage.reasoning.unwrap_or(0) + token_count(Some(value)));
            }
            self.web_search_requests = self
                .web_search_requests
                .max(server_tool_use_web_search_requests(usage));
            output.usage.web_search_requests = self
                .base_usage
                .web_search_requests
                .saturating_add(self.web_search_requests);
        }
        self.recalculate_usage(output, usage_model);
    }

    fn recalculate_usage(&self, output: &mut AssistantMessage, usage_model: &Model) {
        let round = if !self.input_reported {
            crate::types::CacheReadEvidence {
                legacy_unknown: true,
                ..Default::default()
            }
        } else if self.cache_read_reported {
            crate::types::CacheReadEvidence::reported(
                output.usage.input.saturating_sub(self.base_usage.input),
                output
                    .usage
                    .cache_read
                    .saturating_sub(self.base_usage.cache_read),
                output
                    .usage
                    .cache_write
                    .saturating_sub(self.base_usage.cache_write),
            )
        } else {
            crate::types::CacheReadEvidence::unreported()
        };
        output.usage.cache_read_evidence = Some(match &self.base_usage.cache_read_evidence {
            Some(base) => base.combine(&round),
            None => round,
        });
        output.usage.total_tokens = output.usage.input
            + output.usage.output
            + output.usage.cache_read
            + output.usage.cache_write;
        calculate_cost(usage_model, &mut output.usage);
    }

    /// 轮末处理 `pause_turn`：需要续跑时追加本轮新增内容并返回 `true`。
    pub(super) fn finish_round(
        &mut self,
        output: &mut AssistantMessage,
        request_context: &mut TranscriptContext,
    ) -> bool {
        if output.raw_stop_reason.as_deref() != Some("pause_turn") {
            return false;
        }
        if output.content[self.start_content_len..]
            .iter()
            .any(|block| matches!(block, AssistantContentBlock::ToolCall(_)))
        {
            // 本轮包含本地工具调用：交给外层执行工具，下一轮请求带上 tool_result 后自然
            // 继续，而不是在缺少 tool_result 的情况下直接续发。
            output.stop_reason = StopReason::ToolUse;
            return false;
        }
        if self.continuations >= MAX_PAUSE_TURN_CONTINUATIONS
            || output.content.len() <= self.start_content_len
        {
            return false;
        }
        // 只把本轮新增的内容作为 assistant 消息追加回去，避免续跑重复已有内容。
        let mut round_message = output.clone();
        round_message.content = output.content[self.start_content_len..].to_vec();
        request_context
            .0
            .messages
            .push(Message::Assistant(round_message));
        output.stop_reason = StopReason::Pending;
        output.raw_stop_reason = None;
        output.error_message = None;
        self.continuations += 1;
        true
    }
}

/// 读取事件下标（`content_block_start` / `content_block_delta` / `content_block_stop` 共用）。
pub(super) fn event_index(event: &Value) -> i64 {
    u64_field(event, "index").unwrap_or(0) as i64
}

#[cfg(test)]
mod cache_evidence_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_receipts_are_merged_once_and_keep_writes_in_denominator() {
        let model = Model::default();
        let mut output = AssistantMessage::default();
        let mut round = WebSearchRound::default();
        round.begin_round(&output);
        round.apply_message_start_usage(&json!({"input_tokens": 100, "cache_read_input_tokens": 800, "cache_creation_input_tokens": 100}), &mut output, &model);
        round.apply_message_delta_usage(Some(&json!({"output_tokens": 20})), &mut output, &model);
        let evidence = output.usage.cache_read_evidence.as_ref().unwrap();
        assert_eq!(
            (
                evidence.reported_read,
                evidence.reported_prompt,
                evidence.reported_requests
            ),
            (800, 1000, 1)
        );
        round.begin_round(&output);
        round.apply_message_start_usage(&json!({"input_tokens": 1000}), &mut output, &model);
        let evidence = output.usage.cache_read_evidence.unwrap();
        assert_eq!(
            (
                evidence.reported_prompt,
                evidence.reported_requests,
                evidence.unreported_requests
            ),
            (1000, 1, 1)
        );
    }
}
