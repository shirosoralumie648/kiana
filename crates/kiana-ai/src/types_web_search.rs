//! 服务端联网搜索相关的共享类型：`ServerToolUse`、`WebSearchToolResult`、`WebSearchCall`
//! 与 `Citation`，以及它们各自的固定 `type` 判别值。
//!
//! 这些类型在 [`crate::types`] 里再导出，和 `AssistantContentBlock` 的新变体一起构成
//! 模型自带搜索在会话与事件流中的形状；旧会话只有文本/思考/工具调用块，照常解码。

use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

use crate::types::{JsonObject, JsonValue, Message, Model, TranscriptContext};

/// `ServerToolUse`：provider 服务端执行的工具调用（Anthropic `server_tool_use`）。
///
/// 例如模型自带的联网搜索在服务端发起 `web_search` 调用。它和本地 [`crate::types::ToolCall`]
/// 分开保存：上层不会把它当成本地工具去执行，只会原样回放给 provider。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerToolUse {
    /// 固定判别值 `"server_tool_use"`。
    #[serde(rename = "type")]
    pub kind: ServerToolUseKind,
    /// provider 侧的调用 id，和搜索结果块配对。
    pub id: String,
    /// 服务端工具名，例如 `web_search`。
    pub name: String,
    /// 调用参数（流式时先为空对象，随 `input_json_delta` 填充）。
    #[serde(default)]
    pub input: JsonObject,
}

/// 固定判别值 `"server_tool_use"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ServerToolUseKind {
    #[default]
    #[serde(rename = "server_tool_use")]
    ServerToolUse,
}

/// `WebSearchToolResult`：服务端联网搜索的结果（Anthropic `web_search_tool_result`）。
///
/// `content` 原样保留 provider 返回的搜索结果数组或错误对象；`is_error` 是部分实现
/// 附带的错误标记。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchToolResult {
    /// 固定判别值 `"web_search_tool_result"`。
    #[serde(rename = "type")]
    pub kind: WebSearchToolResultKind,
    /// 对应的 [`ServerToolUse::id`]。
    pub tool_use_id: String,
    /// provider 返回的原始结果内容（结果数组或错误对象）。
    #[serde(default)]
    pub content: JsonValue,
    /// 结果是否标记为错误。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

/// 固定判别值 `"web_search_tool_result"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WebSearchToolResultKind {
    #[default]
    #[serde(rename = "web_search_tool_result")]
    WebSearchToolResult,
}

/// `WebSearchCall`：OpenAI Responses 的服务端搜索条目（`web_search_call`）。
///
/// 与 Anthropic 的 `server_tool_use` + `web_search_tool_result` 对应，这里按 Responses
/// 的单个 output item 保存；`action` 原样保留（查询词、来源等）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchCall {
    /// 固定判别值 `"web_search_call"`。
    #[serde(rename = "type")]
    pub kind: WebSearchCallKind,
    /// provider 侧的条目 id。
    pub id: String,
    /// 条目状态（`in_progress` / `searching` / `completed` / `failed` 等）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// 搜索动作详情（如 `{"type":"search","query":"..."}`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<JsonValue>,
}

/// 固定判别值 `"web_search_call"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WebSearchCallKind {
    #[default]
    #[serde(rename = "web_search_call")]
    WebSearchCall,
}

/// `Citation`：模型回答里的引用标注，统一 Anthropic 的 `web_search_result_location`
/// 与 OpenAI 的 `url_citation`。
///
/// 引用独立成块保存，不改动 [`TextContent`](crate::types::TextContent) 的形状，旧会话里的文本块照常解码。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Citation {
    /// 引用类型判别值。
    #[serde(rename = "type")]
    pub kind: CitationKind,
    /// 引用来源 URL。
    #[serde(default)]
    pub url: String,
    /// 来源标题。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 被引用的原文片段（Anthropic 返回）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cited_text: Option<String>,
    /// Anthropic 的加密索引，用于回放引用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_index: Option<String>,
    /// 引用在回答文本里的起始字符下标（OpenAI 返回）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_index: Option<u64>,
    /// 引用在回答文本里的结束字符下标（OpenAI 返回）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_index: Option<u64>,
}

/// 引用类型判别值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CitationKind {
    /// OpenAI Responses 的 `url_citation`。
    #[default]
    #[serde(rename = "url_citation")]
    UrlCitation,
    /// Anthropic 联网搜索的 `web_search_result_location`。
    #[serde(rename = "web_search_result_location")]
    WebSearchResultLocation,
}

/// Trusted caller's snapshot of the first request that declared OpenAI web search.
/// Create it before the first request and pass the same value on every request,
/// including a request that revokes search. It keeps the latest transcript prefix
/// in memory and is not persisted across restarts. Without it, an explicit first
/// request can use search only as a one-shot operation.
#[derive(Clone, Debug)]
pub struct WebSearchReplay {
    pub(crate) model_id: String,
    pub(crate) provider: String,
    pub(crate) api: String,
    pub(crate) messages: Arc<Mutex<Vec<Message>>>,
}

impl WebSearchReplay {
    /// Capture this before the first request. Existing assistant history cannot
    /// establish when a server tool was made available.
    pub fn new(model: &Model, context: &TranscriptContext) -> Option<Self> {
        if context
            .0
            .messages
            .iter()
            .any(|message| matches!(message, Message::Assistant(_)))
        {
            return None;
        }
        Some(Self {
            model_id: model.id.clone(),
            provider: model.provider.clone(),
            api: model.api.clone(),
            messages: Arc::new(Mutex::new(context.0.messages.clone())),
        })
    }
}
