//! Converts stored message and summary records into projected conversation entries.

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{JsonObject, JsonValue, Message};

use crate::messages::{
    create_branch_summary_message, create_compaction_summary_message, create_custom_message,
};

use super::{
    ContextEditEntry, SessionEntry, js_date_constructor_time, js_truthy, json_object_from_value,
};

/// 把宽松解析得到的 `Custom` 消息的 `content: null` 归一化。
///
/// system → `""`，user/assistant/toolResult → `[]`；其它角色或 content 非 null 时原样
/// 克隆。对应 TS `sessionEntryToContextMessages` 的 `{ ...message, content }` 分支。
fn normalize_message_content(message: &AgentMessage) -> AgentMessage {
    let AgentMessage::Custom(object) = message else {
        return message.clone();
    };
    let role = object
        .get("role")
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    let content_is_null = match object.get("content") {
        None => true,
        Some(value) => value.is_null(),
    };
    if !content_is_null {
        return message.clone();
    }
    let replacement = match role {
        "system" => JsonValue::String(String::new()),
        "user" | "assistant" | "toolResult" => JsonValue::Array(Vec::new()),
        _ => return message.clone(),
    };
    let mut object = object.clone();
    object.insert("content".to_string(), replacement);
    AgentMessage::Custom(object)
}

/// 标准消息对象的已知键（kiana-ai 的 typed 形状，camelCase）。
fn known_message_keys(role: &str) -> &'static [&'static str] {
    match role {
        "system" => &[
            "role",
            "content",
            "sections",
            "toolsAdded",
            "toolsRemoved",
            "timestamp",
        ],
        "user" => &["role", "content", "timestamp"],
        "assistant" => &[
            "role",
            "content",
            "api",
            "provider",
            "model",
            "responseModel",
            "responseId",
            "providerThinkingLevel",
            "thinkingLevel",
            "diagnostics",
            "usage",
            "stopReason",
            "deferred",
            "errorMessage",
            "rawStopReason",
            "endTurn",
            "timestamp",
            "durationMs",
        ],
        "toolResult" => &[
            "role",
            "content",
            "toolCallId",
            "toolName",
            "details",
            "usage",
            "nestedCalls",
            "isError",
            "timestamp",
            "durationMs",
        ],
        _ => &[],
    }
}

/// 原始消息对象是否带有 typed 视图之外的键（TS 会原样保留它们）。
fn message_has_extra_keys(raw: &JsonObject, role: &str) -> bool {
    let known = known_message_keys(role);
    !known.is_empty() && raw.keys().any(|key| !known.contains(&key.as_str()))
}

/// 回放原始消息对象（`{...message, content}` 的 `content: null` 归一化）。
fn normalized_raw_message(raw: &JsonObject) -> AgentMessage {
    let role = raw
        .get("role")
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    let content_is_null = raw.get("content").is_none_or(JsonValue::is_null);
    let mut object = raw.clone();
    if content_is_null {
        let replacement = match role {
            "system" => JsonValue::String(String::new()),
            "user" | "assistant" | "toolResult" => JsonValue::Array(Vec::new()),
            _ => return AgentMessage::Custom(Box::new(object)),
        };
        object.insert("content".to_string(), replacement);
    }
    AgentMessage::Custom(Box::new(object))
}

/// 投影一个条目贡献的模型消息（不含 context_edit）。
///
/// 与 TS 一样，`content: null` 的 system/user/assistant/toolResult 消息会被归一化
/// （system → `""`，其余 → `[]`），`custom_message` 的 `content ?? []`、`branch_summary`
/// 的空摘要、`compaction.systemMessage` 都按 TS 处理。
///
/// 从文件加载的 `custom_message` / `compaction` 按原始对象重建消息（`customType` /
/// `display` / `details` / `systemMessage` 的未校验类型原样保留，缺省键被省略，额外键与
/// 键序保留）；通过 append API 新建的条目没有原始对象，使用 typed 视图。
///
/// 表示能力边界（消息条目由 `AgentMessage` 承载，§4.9 冻结为
/// `Standard(Message) | Custom(JsonObject)`）：
/// - `message` 为 `null`/缺失时 TS 读取 `.role` 会抛 TypeError；Rust 在解析阶段把该条目
///   归入 [`SessionEntry::Unknown`]（不进入上下文），因为 `AgentMessage` 无法表示这两个值，
///   且本函数没有错误通道；
/// - `message` 为字符串/数字/数组等非对象时 TS 原样返回它，`compaction.systemMessage`
///   为字符串等真值非对象时同样原样返回；Rust 无法表示非对象 JSON 值，这类值不进入上下文
///   （TS 的 `convertToLlm` 同样会丢弃它们，模型可见上下文一致）。
///
/// 从文件加载的标准消息若带有 typed 视图之外的额外键，会以
/// [`AgentMessage::Custom`] 回放原始对象（键序与额外键原样保留）；通过 append API 新建的
/// 消息没有原始对象，序列化后的 typed 视图即其完整形状。
///
/// TS: `session-manager.ts#sessionEntryToContextMessages`
pub fn session_entry_to_context_messages(entry: &SessionEntry) -> Vec<AgentMessage> {
    if let SessionEntry::CustomMessage(note) = entry
        && note.custom_type == "kiana.prompt.note.v1"
        && note
            .details
            .as_ref()
            .and_then(|data| data.get("schemaVersion"))
            .and_then(JsonValue::as_u64)
            == Some(1)
        && let Some(message) = note
            .details
            .as_ref()
            .and_then(|data| data.get("message"))
            .and_then(|message| serde_json::from_value::<AgentMessage>(message.clone()).ok())
            .filter(|message| matches!(message, AgentMessage::Standard(Message::User(_))))
    {
        return vec![message];
    }
    match entry {
        SessionEntry::Message(entry) => {
            // TS 原样返回 `entry.message`：从文件加载且原始对象带有 typed 视图之外的键时，
            // 回放原始对象（含额外键与键序）；否则用 typed 视图（标准消息）或已存在的
            // `AgentMessage::Custom`（宽松消息）。
            match &entry.raw_message {
                Some(raw)
                    if matches!(&entry.message, AgentMessage::Standard(_))
                        && message_has_extra_keys(raw, entry.message.role()) =>
                {
                    vec![normalized_raw_message(raw)]
                }
                _ => vec![normalize_message_content(&entry.message)],
            }
        }
        SessionEntry::CustomMessage(entry) => match &entry.raw_entry {
            // TS 用原始字段重新构造消息（未校验的类型原样保留、缺省键被省略）。
            Some(raw) => vec![custom_message_from_raw(raw)],
            None => {
                let content = if entry.content.is_null() {
                    JsonValue::Array(Vec::new())
                } else {
                    entry.content.clone()
                };
                let message = create_custom_message(
                    &entry.custom_type,
                    content,
                    entry.display,
                    entry.details.clone(),
                    &entry.timestamp,
                );
                vec![message.to_agent_message()]
            }
        },
        SessionEntry::BranchSummary(entry) => match &entry.raw_entry {
            Some(raw) => branch_summary_message_from_raw(raw).into_iter().collect(),
            None => {
                if entry.summary.is_empty() {
                    vec![]
                } else {
                    let message = create_branch_summary_message(
                        &entry.summary,
                        &entry.from_id,
                        &entry.timestamp,
                    );
                    vec![message.to_agent_message()]
                }
            }
        },
        SessionEntry::Compaction(entry) => {
            let summary = match &entry.raw_entry {
                Some(raw) => compaction_summary_message_from_raw(raw),
                None => create_compaction_summary_message(
                    &entry.summary,
                    entry.tokens_before,
                    &entry.timestamp,
                )
                .to_agent_message(),
            };
            // TS 返回 `entry.systemMessage` 原始对象（额外键与键序保留）；从文件加载时
            // 一律走原始对象，append API 新建的条目才用 typed `SystemMessage`。
            match &entry.raw_entry {
                Some(raw) => match compaction_system_message_from_raw(raw) {
                    Some(system_message) => vec![system_message, summary],
                    None => vec![summary],
                },
                None => match &entry.system_message {
                    Some(system_message) => vec![
                        AgentMessage::Standard(Message::System(system_message.clone())),
                        summary,
                    ],
                    None => vec![summary],
                },
            }
        }
        // 无法解析成 typed 视图的已知类型条目：TS 直接读原始对象。
        SessionEntry::Unknown(object) => match entry.kind() {
            "branch_summary" => branch_summary_message_from_raw(object)
                .into_iter()
                .collect(),
            "custom_message" => vec![custom_message_from_raw(object)],
            "compaction" => {
                let summary = compaction_summary_message_from_raw(object);
                match compaction_system_message_from_raw(object) {
                    Some(system_message) => vec![system_message, summary],
                    None => vec![summary],
                }
            }
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// `createBranchSummaryMessage(summary, fromId, timestamp)` 的原始值版本。
///
/// TS 直接使用 `entry.summary` 等原始字段：`summary` 为假值时不生成消息；`fromId` 缺省
/// （`undefined`）时 `JSON.stringify` 省略该键；`timestamp` 按 `new Date(value).getTime()`
/// 计算（无效为 `NaN`，序列化为 `null`）。返回 `None` 表示 `entry.summary` 为假值。
fn branch_summary_message_from_raw(object: &JsonObject) -> Option<AgentMessage> {
    let summary = object.get("summary")?;
    if !js_truthy(summary) {
        return None;
    }
    let mut message = JsonObject::new();
    message.insert(
        "role".to_string(),
        JsonValue::String("branchSummary".to_string()),
    );
    message.insert("summary".to_string(), summary.clone());
    if let Some(from_id) = object.get("fromId") {
        message.insert("fromId".to_string(), from_id.clone());
    }
    message.insert(
        "timestamp".to_string(),
        json_number_or_null(js_date_constructor_time(object.get("timestamp"))),
    );
    Some(AgentMessage::Custom(Box::new(message)))
}

/// `createCompactionSummaryMessage(summary, tokensBefore, timestamp)` 的原始值版本。
///
/// `summary` / `tokensBefore` 缺省时键被 `JSON.stringify` 省略（TS 里值是 `undefined`）。
fn compaction_summary_message_from_raw(object: &JsonObject) -> AgentMessage {
    let mut message = JsonObject::new();
    message.insert(
        "role".to_string(),
        JsonValue::String("compactionSummary".to_string()),
    );
    if let Some(summary) = object.get("summary") {
        message.insert("summary".to_string(), summary.clone());
    }
    if let Some(tokens_before) = object.get("tokensBefore") {
        message.insert("tokensBefore".to_string(), tokens_before.clone());
    }
    message.insert(
        "timestamp".to_string(),
        json_number_or_null(js_date_constructor_time(object.get("timestamp"))),
    );
    AgentMessage::Custom(Box::new(message))
}

/// `createCustomMessage(customType, content ?? [], display, details, timestamp)` 的原始值版本。
///
/// TS 用条目上的原始字段重新构造对象：`customType` / `display` / `details` 不校验类型，
/// 缺省（`undefined`）时 `JSON.stringify` 省略对应键；`content` 为 `null`/缺省时变成 `[]`；
/// `timestamp` 按 `new Date(value).getTime()` 计算。
fn custom_message_from_raw(object: &JsonObject) -> AgentMessage {
    let mut message = JsonObject::new();
    message.insert("role".to_string(), JsonValue::String("custom".to_string()));
    if let Some(custom_type) = object.get("customType") {
        message.insert("customType".to_string(), custom_type.clone());
    }
    let content = match object.get("content") {
        None | Some(JsonValue::Null) => JsonValue::Array(Vec::new()),
        Some(content) => content.clone(),
    };
    message.insert("content".to_string(), content);
    if let Some(display) = object.get("display") {
        message.insert("display".to_string(), display.clone());
    }
    if let Some(details) = object.get("details") {
        message.insert("details".to_string(), details.clone());
    }
    message.insert(
        "timestamp".to_string(),
        json_number_or_null(js_date_constructor_time(object.get("timestamp"))),
    );
    AgentMessage::Custom(Box::new(message))
}

/// `entry.systemMessage ? [entry.systemMessage, summary] : [summary]` 的原始值版本。
///
/// 真值判断沿用 JSON/JS 语义（`null`/`false`/`0`/`""` 为假，其余为真）；对象原样返回（额外键与键序保留）。
/// 非对象真值（字符串/数字/数组）TS 会原样返回，但 [`AgentMessage`] 的冻结契约只能承载
/// 对象，因此这类值返回 `None`（表示能力边界，见 [`session_entry_to_context_messages`]）。
fn compaction_system_message_from_raw(object: &JsonObject) -> Option<AgentMessage> {
    match object.get("systemMessage") {
        Some(JsonValue::Object(system_message)) => {
            let value = JsonValue::Object(system_message.clone());
            if !js_truthy(&value) {
                return None;
            }
            json_object_from_value(value)
                .map(|system_message| AgentMessage::Custom(Box::new(system_message)))
        }
        _ => None,
    }
}

/// `f64` → JSON 数字；`NaN`/`±Infinity` → `null`（与 `JSON.stringify` 一致）。
fn json_number_or_null(value: f64) -> JsonValue {
    serde_json::Number::from_f64(value)
        .map(JsonValue::Number)
        .unwrap_or(JsonValue::Null)
}

/// 应用一次上下文编辑。
///
/// 无 `edit` 时返回条目的常规投影；`edit.replacement == None` 表示把目标从模型上下文
/// 移除，返回空 `Vec`；否则对每条消息替换 `content`（见 `apply_context_replacement`）。
/// 注意 typed 视图无法区分 `replacement: null` 与缺少该键，两者都按“移除”处理。
pub(super) fn project_context_entry(
    entry: &SessionEntry,
    edit: Option<&ContextEditEntry>,
) -> Vec<AgentMessage> {
    let messages = session_entry_to_context_messages(entry);
    let Some(edit) = edit else {
        return messages;
    };
    let Some(replacement) = &edit.replacement else {
        return Vec::new();
    };
    messages
        .into_iter()
        .map(|message| apply_context_replacement(&message, &replacement.content))
        .collect()
}

/// `{ ...message, content }`。
///
/// 只对 user/assistant/toolResult/custom 角色生效，system 及其它角色原样返回。assistant/
/// toolResult 的字符串替换先包成单个 `{type:"text",text:...}` 块；其余内容原样写入。
/// typed 消息（`Standard`）若无法把替换内容反序列化成对应 content 类型，会退化为
/// `Custom` 消息（保留其余字段 + 原始 content）。
fn apply_context_replacement(message: &AgentMessage, replacement: &JsonValue) -> AgentMessage {
    match message {
        AgentMessage::Custom(object) => {
            let role = object
                .get("role")
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            if !matches!(role, "user" | "assistant" | "toolResult" | "custom") {
                return message.clone();
            }
            // TS：assistant/toolResult 的字符串替换先转成单个 text 块；其余原样。
            let content =
                if (role == "assistant" || role == "toolResult") && replacement.is_string() {
                    text_block_array(replacement.as_str().unwrap_or_default())
                } else {
                    replacement.clone()
                };
            let mut object = object.clone();
            object.insert("content".to_string(), content);
            AgentMessage::Custom(object)
        }
        AgentMessage::Standard(message) => match message {
            Message::User(user) => {
                let Ok(content) =
                    serde_json::from_value::<kiana_ai::types::UserContent>(replacement.clone())
                else {
                    return standard_with_raw_content(message, replacement.clone());
                };
                AgentMessage::Standard(Message::User(kiana_ai::types::UserMessage {
                    role: user.role,
                    content,
                    timestamp: user.timestamp,
                }))
            }
            Message::Assistant(assistant) => {
                let value = assistant_content_blocks(replacement);
                let Ok(content) = serde_json::from_value::<
                    Vec<kiana_ai::types::AssistantContentBlock>,
                >(value.clone()) else {
                    return standard_with_raw_content(message, value);
                };
                let mut assistant = assistant.clone();
                assistant.content = content;
                AgentMessage::Standard(Message::Assistant(assistant))
            }
            Message::ToolResult(tool_result) => {
                let value = tool_result_content_blocks(replacement);
                let Ok(content) =
                    serde_json::from_value::<Vec<kiana_ai::types::UserContentBlock>>(value.clone())
                else {
                    return standard_with_raw_content(message, value);
                };
                let mut tool_result = tool_result.clone();
                tool_result.content = content;
                AgentMessage::Standard(Message::ToolResult(tool_result))
            }
            // system 不在可编辑集合内（TS 的 map 原样返回）。
            Message::System(_) => AgentMessage::Standard(message.clone()),
        },
    }
}

/// 无法用 typed 内容表示的替换：保留消息的其余字段，把 `content` 换成原始值
/// （对应 TS 的 `{ ...message, content }`；Rust 用 `AgentMessage::Custom` 承载）。
fn standard_with_raw_content(message: &Message, content: JsonValue) -> AgentMessage {
    let mut value = serde_json::to_value(message).unwrap_or(JsonValue::Null);
    if let JsonValue::Object(object) = &mut value {
        object.insert("content".to_string(), content);
    }
    match json_object_from_value(value) {
        Some(object) => AgentMessage::Custom(Box::new(object)),
        None => AgentMessage::Custom(Box::default()),
    }
}

/// assistant/toolResult 的字符串替换先转成单个 text 块。
fn assistant_content_blocks(replacement: &JsonValue) -> JsonValue {
    match replacement {
        JsonValue::String(text) => text_block_array(text),
        other => other.clone(),
    }
}

fn tool_result_content_blocks(replacement: &JsonValue) -> JsonValue {
    match replacement {
        JsonValue::String(text) => text_block_array(text),
        other => other.clone(),
    }
}

pub(super) fn text_block_array(text: &str) -> JsonValue {
    JsonValue::Array(vec![serde_json::json!({
        "type": "text",
        "text": text,
    })])
}
