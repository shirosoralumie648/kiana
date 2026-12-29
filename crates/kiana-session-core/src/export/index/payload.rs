//! 按 JS 的键序、数字和转义语义序列化会话载荷。

use indexmap::IndexMap;
use kiana_ai::types::JsonValue;
use kiana_json::js_string::js_quote;

use super::{RenderedToolHtml, SessionData};

/// `renderedTools` 的值：普通对象（键序 = 首次赋值顺序；整数索引键由
/// [`kiana_json::js_object::stringify`] 排到最前）。
///
/// 只重建这一层浅对象（叶值是字符串），因此不触碰条目里可能极深的 JSON；
/// `spread_character_keys` 是 `{...existing}` 从字符串展开出的索引键，与命名键
/// 一起放进同一个对象，由 stringify 统一按 JS 键序输出。
fn rendered_tools_json_value(rendered_tools: &IndexMap<String, RenderedToolHtml>) -> JsonValue {
    let mut outer = serde_json::Map::new();
    for (tool_call_id, rendered) in rendered_tools {
        let mut fields = serde_json::Map::new();
        if let Some(call_html) = &rendered.call_html {
            fields.insert("callHtml".to_string(), JsonValue::String(call_html.clone()));
        }
        if let Some(collapsed) = &rendered.result_html_collapsed {
            fields.insert(
                "resultHtmlCollapsed".to_string(),
                JsonValue::String(collapsed.clone()),
            );
        }
        if let Some(expanded) = &rendered.result_html_expanded {
            fields.insert(
                "resultHtmlExpanded".to_string(),
                JsonValue::String(expanded.clone()),
            );
        }
        for (key, character) in &rendered.spread_character_keys {
            fields.insert(key.clone(), JsonValue::String(character.clone()));
        }
        outer.insert(tool_call_id.clone(), JsonValue::Object(fields));
    }
    JsonValue::Object(outer)
}

/// `JSON.stringify(sessionData)`（`generateHtml` 在 base64 之前的序列化）。
///
/// 不能走 `serde_json::to_value(&SessionData)`：那会递归遍历每个条目，模型可控的
/// 深嵌套 JSON（约 7,000 层）就会栈溢出并 abort 整个进程，而 TS 的 `JSON.stringify`
/// 到 30 万层仍成功。这里按 TS 对象字面量的键序手工拼接，条目逐个用**迭代**的
/// [`kiana_json::js_object::stringify`] 直接写出（借用原值，不克隆整棵树）：
///
/// ```text
/// {"header":…,"entries":[…],"leafId":…,"systemPrompt":…,"tools":[…],"renderedTools":{…}}
/// ```
///
/// `undefined` 的键（`None`）省略；`header` 恒写出（无 header 时为 `null`）。
pub(super) fn session_data_json_string(
    session_data: &SessionData,
    hide_prompt_notes: bool,
) -> String {
    let mut out = String::new();
    out.push_str("{\"header\":");
    out.push_str(&kiana_json::js_object::stringify(&session_data.header));
    out.push_str(",\"entries\":[");
    for (index, entry) in session_data.entries.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        if hide_prompt_notes
            && entry.get("type").and_then(JsonValue::as_str) == Some("custom_message")
            && entry.get("customType").and_then(JsonValue::as_str) == Some("kiana.prompt.note.v1")
        {
            let mut placeholder = serde_json::Map::new();
            for key in [
                "type",
                "customType",
                "id",
                "parentId",
                "timestamp",
                "display",
            ] {
                if let Some(value) = entry.get(key) {
                    placeholder.insert(key.to_string(), value.clone());
                }
            }
            out.push_str(&kiana_json::js_object::stringify(&JsonValue::Object(
                placeholder,
            )));
        } else {
            out.push_str(&kiana_json::js_object::stringify(entry));
        }
    }
    out.push(']');
    if let Some(leaf_id) = &session_data.leaf_id {
        out.push_str(",\"leafId\":");
        out.push_str(&kiana_json::js_object::stringify(leaf_id));
    }
    if let Some(system_prompt) = &session_data.system_prompt {
        out.push_str(",\"systemPrompt\":");
        out.push_str(&js_quote(system_prompt));
    }
    if let Some(tools) = &session_data.tools {
        out.push_str(",\"tools\":[");
        for (index, tool) in tools.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            // 键序：`name`、`description`、`parameters`（TS 的 `map` 字面量）。
            out.push_str("{\"name\":");
            out.push_str(&js_quote(&tool.name));
            out.push_str(",\"description\":");
            out.push_str(&js_quote(&tool.description));
            out.push_str(",\"parameters\":");
            out.push_str(&kiana_json::js_object::stringify(&tool.parameters));
            out.push('}');
        }
        out.push(']');
    }
    if let Some(rendered_tools) = &session_data.rendered_tools {
        out.push_str(",\"renderedTools\":");
        out.push_str(&kiana_json::js_object::stringify(
            &rendered_tools_json_value(rendered_tools),
        ));
    }
    out.push('}');
    out
}
