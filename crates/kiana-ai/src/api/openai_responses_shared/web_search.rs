//! OpenAI Responses 服务端联网搜索的解析与状态更新。
//!
//! 从 `openai_responses_shared` 拆出，保持主文件与 `process_responses_stream`
//! 的函数长度在架构限制内：这里负责 `web_search_call` 条目、引用 annotations、
//! usage 搜索计数，以及回放时构造 `web_search_call` 输入项。

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::{Slot, SlotKind, field, non_empty_str, output_index};
use crate::types::{
    AssistantContentBlock, AssistantMessage, Citation, CitationKind, WebSearchCall,
    WebSearchCallKind,
};

/// 把 assistant 内容里的服务端搜索条目转成 Responses 输入项，保持与上一轮响应
/// 一致的 item 形状。
pub(super) fn push_replay_item(output: &mut Vec<Value>, call: &WebSearchCall) {
    let mut item = Map::new();
    item.insert("type".into(), Value::String("web_search_call".into()));
    item.insert("id".into(), Value::String(call.id.clone()));
    item.insert(
        "status".into(),
        Value::String(call.status.clone().unwrap_or_else(|| "completed".into())),
    );
    if let Some(action) = &call.action {
        item.insert("action".into(), action.clone());
    }
    output.push(Value::Object(item));
}

/// `createSlot` 的 `web_search_call` 分支：只记录到内容块里，不推本地工具 start 事件。
pub(super) fn create_slot(
    item: &Value,
    key: Option<i64>,
    output: &mut AssistantMessage,
    slots: &mut HashMap<Option<i64>, Slot>,
) -> Option<usize> {
    output
        .content
        .push(AssistantContentBlock::WebSearchCall(WebSearchCall {
            kind: WebSearchCallKind::WebSearchCall,
            id: field(item, "id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            status: field(item, "status")
                .and_then(Value::as_str)
                .map(str::to_string),
            action: field(item, "action").cloned(),
        }));
    let content_index = output.content.len() - 1;
    slots.insert(
        key,
        Slot {
            kind: SlotKind::WebSearch,
            content_index,
            input: None,
        },
    );
    Some(content_index)
}

/// 处理 `response.web_search_call.*` 状态事件：更新对应块；缺少槽位时按 item_id 补建。
pub(super) fn handle_status_event(
    event_type: &str,
    event: &Value,
    output: &mut AssistantMessage,
    output_slots: &mut HashMap<Option<i64>, Slot>,
) {
    let key = output_index(event);
    let index = match output_slots
        .get(&key)
        .and_then(|slot| slot.get(SlotKind::WebSearch))
    {
        Some(index) => index,
        None => {
            let item_id = field(event, "item_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            output
                .content
                .push(AssistantContentBlock::WebSearchCall(WebSearchCall {
                    kind: WebSearchCallKind::WebSearchCall,
                    id: item_id,
                    status: None,
                    action: None,
                }));
            let index = output.content.len() - 1;
            output_slots.insert(
                key,
                Slot {
                    kind: SlotKind::WebSearch,
                    content_index: index,
                    input: None,
                },
            );
            index
        }
    };
    let status = match event_type {
        "response.web_search_call.in_progress" => "in_progress",
        "response.web_search_call.searching" => "searching",
        "response.web_search_call.completed" => "completed",
        "response.web_search_call.failed" => "failed",
        _ => return,
    };
    if let Some(AssistantContentBlock::WebSearchCall(block)) = output.content.get_mut(index) {
        block.status = Some(status.to_string());
        if let Some(action) = field(event, "action") {
            block.action = Some(action.clone());
        }
    }
}

/// 处理引用相关事件：`annotation.added` 与 `content_part.done`（后者带完整
/// annotations；重复条目由 [`push_citation`] 去重）。
pub(super) fn handle_annotation_event(
    event_type: &str,
    event: &Value,
    output: &mut AssistantMessage,
) {
    match event_type {
        "response.output_text.annotation.added" => {
            if let Some(annotation) = field(event, "annotation")
                && let Some(citation) = citation_from_annotation(annotation)
            {
                push_citation(output, citation);
            }
        }
        "response.content_part.done" => {
            if let Some(part) = field(event, "part") {
                collect_part_annotations(part, output);
            }
        }
        _ => {}
    }
}

/// 处理 `output_item.done` 的 `web_search_call` 条目：用最终 item 覆盖块字段。
pub(super) fn finish_item(item: &Value, output: &mut AssistantMessage, content_index: usize) {
    if let Some(AssistantContentBlock::WebSearchCall(block)) = output.content.get_mut(content_index)
    {
        if let Some(id) = non_empty_str(field(item, "id")) {
            block.id = id.to_string();
        }
        if let Some(status) = field(item, "status").and_then(Value::as_str) {
            block.status = Some(status.to_string());
        }
        if let Some(action) = field(item, "action") {
            block.action = Some(action.clone());
        }
    }
}

/// 从 Responses annotation 解析引用。
///
/// 官方事件里的 `url_citation` 是扁平的 `{type, url, title, start_index, end_index}`；
/// 兼容部分网关包一层 `url_citation` 对象的写法。缺 url 的条目忽略。
fn citation_from_annotation(annotation: &Value) -> Option<Citation> {
    let inner = field(annotation, "url_citation")
        .filter(|value| value.is_object())
        .unwrap_or(annotation);
    let kind = match field(inner, "type")
        .or_else(|| field(annotation, "type"))
        .and_then(Value::as_str)
    {
        Some("url_citation") => CitationKind::UrlCitation,
        Some("web_search_result_location") => CitationKind::WebSearchResultLocation,
        _ => return None,
    };
    let url = field(inner, "url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if url.is_empty() {
        return None;
    }
    Some(Citation {
        kind,
        url,
        title: field(inner, "title")
            .and_then(Value::as_str)
            .map(str::to_string),
        cited_text: field(inner, "cited_text")
            .and_then(Value::as_str)
            .map(str::to_string),
        encrypted_index: field(inner, "encrypted_index")
            .and_then(Value::as_str)
            .map(str::to_string),
        start_index: field(inner, "start_index").and_then(Value::as_u64),
        end_index: field(inner, "end_index").and_then(Value::as_u64),
    })
}

/// 追加引用块；按 (type, url, title, 起止下标, cited_text) 去重，避免
/// `annotation.added`、`content_part.done` 与 `output_item.done` 重复上报同一条引用。
fn push_citation(output: &mut AssistantMessage, citation: Citation) {
    let duplicate = output.content.iter().any(|block| {
        let AssistantContentBlock::Citation(existing) = block else {
            return false;
        };
        existing.kind == citation.kind
            && existing.url == citation.url
            && existing.title == citation.title
            && existing.start_index == citation.start_index
            && existing.end_index == citation.end_index
            && existing.cited_text == citation.cited_text
    });
    if !duplicate {
        output
            .content
            .push(AssistantContentBlock::Citation(citation));
    }
}

/// 从 `output_text` 内容项的 `annotations` 数组收集引用。
fn collect_part_annotations(part: &Value, output: &mut AssistantMessage) {
    let Some(annotations) = field(part, "annotations").and_then(Value::as_array) else {
        return;
    };
    for annotation in annotations {
        if let Some(citation) = citation_from_annotation(annotation) {
            push_citation(output, citation);
        }
    }
}

/// 从 message item 的所有 content 项里收集引用。
pub(super) fn collect_message_annotations(item: &Value, output: &mut AssistantMessage) {
    let Some(parts) = field(item, "content").and_then(Value::as_array) else {
        return;
    };
    for part in parts {
        collect_part_annotations(part, output);
    }
}

/// 把终态 `response.output` 里的 `web_search_call` 与引用同步进消息，补齐流式事件
/// 缺失（例如非流式响应或只收到终态事件）的情况；已有条目按 id / 引用键去重。
pub(super) fn apply_web_search_response_output(
    response_output: &[Value],
    output: &mut AssistantMessage,
) {
    for item in response_output {
        match field(item, "type").and_then(Value::as_str) {
            Some("web_search_call") => {
                let id = field(item, "id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let status = field(item, "status")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let action = field(item, "action").cloned();
                let existing = output.content.iter().position(|block| {
                    matches!(
                        block,
                        AssistantContentBlock::WebSearchCall(call)
                            if !id.is_empty() && call.id == id
                    )
                });
                if let Some(index) = existing {
                    if let Some(AssistantContentBlock::WebSearchCall(call)) =
                        output.content.get_mut(index)
                    {
                        if status.is_some() {
                            call.status = status;
                        }
                        if action.is_some() {
                            call.action = action;
                        }
                    }
                } else {
                    output
                        .content
                        .push(AssistantContentBlock::WebSearchCall(WebSearchCall {
                            kind: WebSearchCallKind::WebSearchCall,
                            id: id.to_string(),
                            status,
                            action,
                        }));
                }
            }
            Some("message") => collect_message_annotations(item, output),
            _ => {}
        }
    }
}

/// 从 Responses usage 读取服务端联网搜索次数。
///
/// 官方字段是 `tool_usage.web_search.num_requests`；同时兼容 `requests` 与
/// `server_tool_use.web_search_requests` 两种网关别名。
pub(super) fn responses_web_search_requests(usage: &Value) -> u32 {
    let count = field(usage, "tool_usage")
        .and_then(|tool_usage| field(tool_usage, "web_search"))
        .and_then(|web_search| {
            field(web_search, "num_requests").or_else(|| field(web_search, "requests"))
        })
        .and_then(Value::as_u64)
        .or_else(|| {
            field(usage, "server_tool_use")
                .and_then(|server_tool_use| field(server_tool_use, "web_search_requests"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0);
    count.min(u32::MAX as u64) as u32
}
