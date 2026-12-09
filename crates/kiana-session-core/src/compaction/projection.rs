//! 恢复无法类型化的会话消息与上下文投影。

use std::borrow::Cow;

use crate::session_manager::{
    ProjectedSessionEntry, SessionEntry, SessionMessageEntry, SessionMessageType,
    SessionProjection, session_entry_to_context_messages,
};
use indexmap::IndexMap;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::JsonValue;

/// 把 kiana-session-core 降级为 [`SessionEntry::Unknown`] 的 `type: "message"` 条目重建为 typed
/// 消息条目。
///
/// TS 加载会话文件时不做字段校验：`timestamp` 等结构字段类型异常（例如数字时间戳）不会
/// 影响 `entry.type === "message"` 的判断，消息照常进入上下文。kiana-session-core 对这类条目
/// 退回 [`SessionEntry::Unknown`]，而 `session_entry_to_context_messages` 对未知 `message`
/// 条目返回空。这里用原始 `message` 对象重建 typed 条目（消息以
/// [`AgentMessage::Custom`] 承载，`session_entry_to_context_messages` 会归一化
/// `content: null`），使投影、切点与 token 估算基于同一份消息表示。
///
/// `message` 不是对象（字符串/数字/数组/null）时 `AgentMessage` 无法表示，保持原条目；
/// TS 的原样透传值同样会被 `convertToLlm` 丢弃，模型可见上下文一致。
pub(super) fn recover_unknown_message_entry(entry: &SessionEntry) -> Option<SessionEntry> {
    let SessionEntry::Unknown(object) = entry else {
        return None;
    };
    if entry.kind() != "message" {
        return None;
    }
    let JsonValue::Object(message) = object.get("message")? else {
        return None;
    };
    Some(SessionEntry::Message(SessionMessageEntry {
        kind: SessionMessageType::Marker,
        id: entry.id().to_string(),
        parent_id: entry.parent_id().map(str::to_string),
        // 时间戳对消息投影无意义；非字符串值归一为空串。
        timestamp: entry.timestamp().unwrap_or_default().to_string(),
        message: AgentMessage::Custom(Box::new(
            message
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        )),
        raw_message: None,
    }))
}

/// 条目贡献的上下文消息（含 Unknown `message` 条目的修复）。
///
/// TS 的 `sessionEntryToContextMessages(entry)` 直接读取原始条目；本函数在
/// kiana-session-core 的 `Unknown` 回退上补回 `type: "message"` 的消息。
///
/// TS: `session-manager.ts#sessionEntryToContextMessages` 的调用点
pub(crate) fn context_messages_for_entry(entry: &SessionEntry) -> Vec<AgentMessage> {
    match recover_unknown_message_entry(entry) {
        Some(recovered) => session_entry_to_context_messages(&recovered),
        None => session_entry_to_context_messages(entry),
    }
}

/// 修复一组路径条目中的 Unknown `message` 条目（供投影使用）。
///
/// 只有存在可修复条目时才克隆；顺序与下标保持不变。
pub(super) fn recovered_path_entries(entries: &[SessionEntry]) -> Cow<'_, [SessionEntry]> {
    if !entries
        .iter()
        .any(|entry| recover_unknown_message_entry(entry).is_some())
    {
        return Cow::Borrowed(entries);
    }
    Cow::Owned(
        entries
            .iter()
            .map(|entry| recover_unknown_message_entry(entry).unwrap_or_else(|| entry.clone()))
            .collect(),
    )
}

/// `context_edit` 对目标消息的效果。
enum ContextEditEffect {
    /// `replacement === null`：从模型上下文省略目标。
    Omit,
    /// `replacement.content`。
    Replace(JsonValue),
}

/// 从投影条目收集 `context_edit` 的效果（后出现的覆盖先出现的）。
///
/// 与 `buildSessionProjection` 一样只扫描进入投影的条目：typed 条目按 session-core 的语义
/// 处理，原始对象条目按 TS 的运行期字段读取。
fn projected_context_edits(
    entries: &[ProjectedSessionEntry],
) -> IndexMap<String, ContextEditEffect> {
    let mut edits: IndexMap<String, ContextEditEffect> = IndexMap::new();
    for entry in entries {
        match &entry.source_entry {
            SessionEntry::ContextEdit(edit) => {
                let effect = match &edit.replacement {
                    Some(replacement) => ContextEditEffect::Replace(replacement.content.clone()),
                    None => ContextEditEffect::Omit,
                };
                edits.insert(edit.target_id.clone(), effect);
            }
            SessionEntry::Unknown(object) if entry.source_entry.kind() == "context_edit" => {
                let Some(target_id) = object.get("targetId").and_then(JsonValue::as_str) else {
                    continue;
                };
                match object.get("replacement") {
                    Some(JsonValue::Null) => {
                        edits.insert(target_id.to_string(), ContextEditEffect::Omit);
                    }
                    Some(JsonValue::Object(replacement)) => {
                        if let Some(content) = replacement.get("content") {
                            edits.insert(
                                target_id.to_string(),
                                ContextEditEffect::Replace(content.clone()),
                            );
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    edits
}

/// `{ ...message, content }`（`session-manager.ts#projectContextEntry` 的原始对象分支）。
fn apply_context_replacement_to_custom(
    message: AgentMessage,
    replacement: &JsonValue,
) -> AgentMessage {
    let AgentMessage::Custom(mut object) = message else {
        return message;
    };
    let role = object
        .get("role")
        .and_then(JsonValue::as_str)
        .unwrap_or_default()
        .to_string();
    if !matches!(
        role.as_str(),
        "user" | "assistant" | "toolResult" | "custom"
    ) {
        return AgentMessage::Custom(object);
    }
    // TS：assistant/toolResult 的字符串替换先转成单个 text 块；其余原样。
    let content = if (role == "assistant" || role == "toolResult") && replacement.is_string() {
        JsonValue::Array(vec![serde_json::json!({
            "type": "text",
            "text": replacement.as_str().unwrap_or_default(),
        })])
    } else {
        replacement.clone()
    };
    object.insert("content".to_string(), content);
    AgentMessage::Custom(object)
}

/// TS `buildContextEntries` 永远跳过压缩点之前的 system 消息；kiana-session-core 只识别 typed
/// message 条目，Unknown 的 system 消息会被错误地留在投影里。补回消息时跳过它们。
fn is_pre_compaction_system_message(entry: &SessionEntry, branch_entries: &[SessionEntry]) -> bool {
    let Some(compaction_index) = branch_entries
        .iter()
        .rposition(|entry| entry.kind() == "compaction")
    else {
        return false;
    };
    let Some(entry_index) = branch_entries
        .iter()
        .position(|candidate| candidate.id() == entry.id())
    else {
        return false;
    };
    entry_index < compaction_index
        && matches!(entry, SessionEntry::Unknown(object)
            if object
                .get("message")
                .and_then(|message| message.get("role"))
                .and_then(JsonValue::as_str)
                == Some("system"))
}

/// 补回 kiana-session-core 在投影阶段丢掉的 Unknown `message` 消息。
///
/// 外部调用方（kiana-session）的投影由 `buildSessionProjection` 生成，其 `Unknown` 回退会让
/// 结构字段异常的 message 条目丢失消息；TS 不校验字段，消息仍然进入上下文。这里按原始条目
/// 重建消息，并应用 `context_edit` 的省略/替换语义以及压缩点之前 system 消息的排除规则。
///
/// 没有可修复条目时直接借用原投影（零拷贝，正常路径无额外开销）。
///
/// 只有存在“Unknown `message` 且投影为空”的条目时才克隆投影并重算 `messages`。
pub(super) fn recovered_projection<'a>(
    projection: &'a SessionProjection,
    branch_entries: &[SessionEntry],
) -> Cow<'a, SessionProjection> {
    let needs_recovery = projection.entries.iter().any(|entry| {
        entry.messages.is_empty()
            && entry.source_entry.kind() == "message"
            && matches!(entry.source_entry, SessionEntry::Unknown(_))
            && recover_unknown_message_entry(&entry.source_entry).is_some()
    });
    if !needs_recovery {
        return Cow::Borrowed(projection);
    }

    let edits = projected_context_edits(&projection.entries);
    let mut recovered = projection.clone();
    // 只处理“投影为空且能修复”的条目；其余条目与顺序保持不变。
    for entry in &mut recovered.entries {
        if !entry.messages.is_empty()
            || entry.source_entry.kind() != "message"
            || !matches!(entry.source_entry, SessionEntry::Unknown(_))
        {
            continue;
        }
        if is_pre_compaction_system_message(&entry.source_entry, branch_entries) {
            continue;
        }
        let messages = context_messages_for_entry(&entry.source_entry);
        if messages.is_empty() {
            continue;
        }
        entry.messages = match edits.get(entry.source_entry.id()) {
            Some(ContextEditEffect::Omit) => Vec::new(),
            Some(ContextEditEffect::Replace(replacement)) => messages
                .into_iter()
                .map(|message| apply_context_replacement_to_custom(message, replacement))
                .collect(),
            None => messages,
        };
    }
    // 重建扁平消息列表，保持 projection.messages 与 entries 一致。
    recovered.messages = recovered
        .entries
        .iter()
        .flat_map(|entry| entry.messages.iter().cloned())
        .collect();
    Cow::Owned(recovered)
}
