//! OpenAI Responses 服务端联网搜索工具声明。
//!
//! 调用方显式开启 `webSearch`、当前是 OpenAI 官方 provider 且本地没有 `web_search`
//! 工具时，在顶层 `tools` 追加 `{"type":"web_search"}`。已有本地搜索工具时不追加，
//! 保证同一请求只暴露一个搜索工具。

use serde_json::{Map, Value};

use crate::types::{JsonObject, Model, TranscriptContext};
use crate::utils::transcript::TranscriptToolSupport;

/// 按需向 Responses 顶层工具列表追加服务端联网搜索工具。
pub(super) fn append_server_web_search(
    request_tools: &mut Vec<Value>,
    model: &Model,
    context: &TranscriptContext,
    extra: &JsonObject,
    tool_support: TranscriptToolSupport,
) {
    let enabled = model.provider == "openai"
        && extra.get("webSearch").and_then(Value::as_bool) == Some(true)
        // Changes 级别下顶层 tools 必须为空（工具都走 input 的 additional_tools），
        // 不在顶层追加服务端搜索工具，避免破坏该协议约定。
        && tool_support != TranscriptToolSupport::Changes
        && !crate::cache_engineering::tools_for_request(&context.0.messages)
            .iter()
            .any(|tool| tool.name == "web_search");
    if !enabled {
        return;
    }
    let mut item = Map::new();
    item.insert("type".into(), Value::String("web_search".into()));
    request_tools.push(Value::Object(item));
}
