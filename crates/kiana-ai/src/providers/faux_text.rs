//! faux provider 的助手内容文本化（`assistantContentToText`）。
//!
//! text 取正文、thinking 取思考内容、toolCall 取 `name:JSON.stringify(arguments)`，
//! 服务端搜索与引用块按同样语义序列化，块之间用 `\n` 连接。
//! 序列化走 `kiana_json` 的 JS `JSON.stringify` 语义，保证 token 估算与 TS 同形。

use crate::types::AssistantContentBlock;

use super::faux::js_object_stringify;

/// `assistantContentToText`：把助手内容块拼成用于 token 估算的文本。
pub(super) fn assistant_content_to_text(content: &[AssistantContentBlock]) -> String {
    content
        .iter()
        .map(|block| match block {
            AssistantContentBlock::Text(text) => text.text.clone(),
            AssistantContentBlock::Thinking(thinking) => thinking.thinking.clone(),
            AssistantContentBlock::ToolCall(tool_call) => format!(
                "{}:{}",
                tool_call.name,
                js_object_stringify(
                    &serde_json::to_value(&tool_call.arguments)
                        .expect("tool arguments serialize to JSON")
                )
            ),
            AssistantContentBlock::ServerToolUse(tool) => format!(
                "{}:{}",
                tool.name,
                js_object_stringify(
                    &serde_json::to_value(&tool.input)
                        .expect("server tool input serializes to JSON")
                )
            ),
            AssistantContentBlock::WebSearchToolResult(result) => {
                js_object_stringify(&result.content)
            }
            AssistantContentBlock::WebSearchCall(call) => match &call.action {
                Some(action) => js_object_stringify(action),
                None => call.id.clone(),
            },
            AssistantContentBlock::Citation(citation) => {
                let mut parts = vec![citation.url.clone()];
                if let Some(title) = &citation.title {
                    parts.push(title.clone());
                }
                if let Some(cited_text) = &citation.cited_text {
                    parts.push(cited_text.clone());
                }
                parts.join("\n")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
