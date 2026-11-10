//! W-02：active Work 的请求级上下文投影与 `ContextRevision`。
//!
//! 设计约束（`docs/specs/01_KIANA_PRODUCT_SPEC.md` §4.3/§4.4）：
//!
//! - 选择是**显式**的：用户/SDK 调 [`AgentSession::set_active_work`] 写一条 custom
//!   entry（`kiana.work.focus`），不在自然语言里做语义猜测。
//! - custom entry 不进入 LLM 上下文，只作为历史归属的分界标记：两个 focus 标记之间
//!   的消息属于对应 Work。请求时只投影“当前 Work 的片段 + 第一个标记之前的公共
//!   基线 + system/compaction 条目”，其它 Work 的片段只从**请求副本**移除。
//! - 持久化的 JSONL 时间线永远不删改；没有 active Work 时投影与旧行为逐字节一致。
//! - 若当前投影里找不到 focus 标记（被压缩裁剪掉，或旧会话），退化为完整投影并在
//!   revision 里记录 `focusApplied=false`，绝不因为标记缺失而丢失上下文。
//!
//! 已知边界：压缩摘要属于公共基线，若摘要写在 B 的片段之后，可能包含 B 的信息；
//! 按 Work 分别压缩不在 W-02 范围内（见 ADR-009/W-02 记录）。

use kiana_agent_core::types::{AgentContext, AgentMessage};
use kiana_ai::types::JsonValue;
use kiana_session_core::session_manager::{SessionEntry, SessionProjection};
use serde::{Deserialize, Serialize};

use crate::subagent::{WorkId, WorkRecord, WorkState, WorkTerminal};

/// active Work 标记的 custom entry 类型。
pub const ACTIVE_WORK_CUSTOM_TYPE: &str = "kiana.work.focus";

/// 上下文策略版本；策略变化时必须递增，revision 里如实记录。
pub const WORK_CONTEXT_POLICY_VERSION: u32 = 1;

/// `append_custom_entry` 的 data：workId 写成十进制字符串（与 durable 账本一致，
/// 避免 > 2^53 的 WorkId 在 JS 数字语义下舍入）；`null` 表示清除选择。
pub fn focus_marker_data(work_id: Option<WorkId>) -> JsonValue {
    match work_id {
        Some(work_id) => serde_json::json!({"workId": work_id.0.to_string()}),
        None => serde_json::json!({"workId": JsonValue::Null}),
    }
}

/// 解析一条 custom entry；返回 `None` 表示不是 focus 标记，`Some(None)` 表示
/// “清除选择/数据损坏”，`Some(Some(id))` 表示选中了某个 Work。
pub fn focus_work_id(entry: &SessionEntry) -> Option<Option<WorkId>> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.custom_type != ACTIVE_WORK_CUSTOM_TYPE {
        return None;
    }
    let Some(data) = custom.data.as_ref() else {
        return Some(None);
    };
    let parsed = match data.get("workId") {
        None | Some(JsonValue::Null) => None,
        Some(JsonValue::String(text)) => text
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .map(WorkId),
        Some(JsonValue::Number(number)) => number.as_i64().filter(|id| *id > 0).map(WorkId),
        Some(_) => None,
    };
    Some(parsed)
}

/// 从一条分支（按时间顺序）取最后一次 focus 选择。
pub fn active_work_from_entries(entries: &[SessionEntry]) -> Option<WorkId> {
    entries.iter().filter_map(focus_work_id).last().flatten()
}

/// 作用域投影结果；`source_entry_ids` 供 `ContextRevision` 审计。
#[derive(Debug, Clone, PartialEq)]
pub struct ScopedProjection {
    /// 本次请求允许的模型消息。
    pub messages: Vec<AgentMessage>,
    /// 被包含的消息条目 id（按投影顺序）。
    pub included_entry_ids: Vec<String>,
    /// 从请求副本里移除的条目数（不是从时间线删除）。
    pub excluded_entries: usize,
    /// 是否真的按 focus 标记过滤（false = 完整投影/退化）。
    pub focus_applied: bool,
    /// 当前选中的 Work。
    pub work_id: Option<WorkId>,
}

/// 无 active Work / 无法归属时的完整投影。
pub fn unscoped_projection(projection: &SessionProjection) -> ScopedProjection {
    let included_entry_ids = projection
        .entries
        .iter()
        .filter(|entry| !entry.messages.is_empty())
        .map(|entry| entry.source_entry.id().to_string())
        .collect();
    ScopedProjection {
        messages: projection.messages.clone(),
        included_entry_ids,
        excluded_entries: 0,
        focus_applied: false,
        work_id: None,
    }
}

/// 按 focus 标记过滤投影。
///
/// 保留规则（确定性、无模型参与）：
/// 1. 第一条 focus 标记之前的消息是公共基线，始终保留；
/// 2. 当前 Work 片段保留，其它 Work 片段只从请求副本移除；
/// 3. `compaction` 摘要与 system 消息属于可信/收敛基线，始终保留；
/// 4. 投影里没有任何 focus 标记时退化为完整投影。
pub fn scope_projection(
    projection: &SessionProjection,
    active_work_id: Option<WorkId>,
) -> ScopedProjection {
    let Some(active) = active_work_id else {
        return unscoped_projection(projection);
    };
    let mut focus: Option<WorkId> = None;
    let mut saw_marker = false;
    let mut messages = Vec::new();
    let mut included_entry_ids = Vec::new();
    let mut excluded_entries = 0usize;
    for projected in &projection.entries {
        if let Some(marker) = focus_work_id(&projected.source_entry) {
            saw_marker = true;
            focus = marker;
            continue;
        }
        if projected.messages.is_empty() {
            continue;
        }
        let always_keep = matches!(&projected.source_entry, SessionEntry::Compaction(_))
            || projected
                .messages
                .iter()
                .all(|message| message.role() == "system");
        if always_keep || focus.is_none() || focus == Some(active) {
            messages.extend(projected.messages.iter().cloned());
            included_entry_ids.push(projected.source_entry.id().to_string());
        } else {
            excluded_entries = excluded_entries.saturating_add(1);
        }
    }
    if !saw_marker {
        // 标记被压缩裁剪或来自旧会话：完整投影最安全；revision 记录退化事实。
        let mut unscoped = unscoped_projection(projection);
        unscoped.work_id = Some(active);
        return unscoped;
    }
    ScopedProjection {
        messages,
        included_entry_ids,
        excluded_entries,
        focus_applied: true,
        work_id: Some(active),
    }
}

/// 一次实际请求的上下文版本记录（只读、可序列化；不含请求正文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextRevision {
    /// 由会话 id + 请求摘要 + 时间戳派生的稳定 id。
    pub revision_id: String,
    /// 会话 id。
    pub conversation_id: String,
    /// 参与本次请求的 Work（十进制字符串）。
    pub work_ids: Vec<String>,
    /// 请求角色（当前固定 `request`）。
    pub role: String,
    /// 策略版本。
    pub policy_version: u32,
    /// 被包含的消息条目 id。
    pub source_entry_ids: Vec<String>,
    /// 从请求副本移除的条目数。
    pub excluded_entries: usize,
    /// 是否真的应用了 Work 作用域过滤。
    pub focus_applied: bool,
    /// 估算 token。
    pub token_estimate: u64,
    /// 请求消息 + 工具名的 sha256（不保存正文）。
    pub final_request_digest: String,
    /// 创建时间（毫秒）。
    pub created_at_ms: u64,
}

/// 请求摘要：消息 JSON（走 kiana-json 的数字/键序规则）+ 工具名。
pub fn request_digest(messages: &[AgentMessage], tool_names: &[String]) -> String {
    let payload = serde_json::json!({
        "messages": messages,
        "tools": tool_names,
    });
    let text = kiana_json::stringify(&kiana_json::normalize_numbers(payload));
    crate::subagent::result::sha256_hex(text.as_bytes())
}

/// 由最终请求上下文构造 revision。调用点必须在所有请求副本注入（hook/recovery/
/// memory/work context）之后再调用，保证摘要覆盖实际要发送的内容。
pub fn build_context_revision(
    conversation_id: &str,
    scoped: &ScopedProjection,
    final_context: &AgentContext,
    token_estimate: u64,
    created_at_ms: u64,
) -> ContextRevision {
    let tool_names: Vec<String> = final_context
        .tools
        .as_ref()
        .map(|tools| tools.iter().map(|tool| tool.name.clone()).collect())
        .unwrap_or_default();
    let final_request_digest = request_digest(&final_context.messages, &tool_names);
    let revision_id = crate::subagent::result::sha256_hex(
        format!(
            "{conversation_id}:{final_request_digest}:{created_at_ms}:{WORK_CONTEXT_POLICY_VERSION}"
        )
        .as_bytes(),
    );
    ContextRevision {
        revision_id,
        conversation_id: conversation_id.to_string(),
        work_ids: scoped
            .work_id
            .map(|work_id| vec![work_id.0.to_string()])
            .unwrap_or_default(),
        role: "request".to_string(),
        policy_version: WORK_CONTEXT_POLICY_VERSION,
        source_entry_ids: scoped.included_entry_ids.clone(),
        excluded_entries: scoped.excluded_entries,
        focus_applied: scoped.focus_applied,
        token_estimate,
        final_request_digest,
        created_at_ms,
    }
}

/// 构造注入请求副本的 `<work-context>` 系统消息（有界、XML 转义）。
pub fn work_context_attachment(record: &WorkRecord) -> String {
    let status = match &record.state {
        WorkState::Running { .. } => "running",
        WorkState::Terminal { result, .. } => result.terminal.status(),
    };
    let mut text = format!(
        "<work-context workId=\"{}\" status=\"{}\" profile=\"{}\">\n",
        record.work_id.0,
        escape_xml(status),
        escape_xml(&record.request.profile)
    );
    text.push_str(&format!(
        "objective: {}\n",
        escape_xml(&bound(&record.request.prompt, 2000))
    ));
    if !record.request.acceptance_criteria.is_empty() {
        text.push_str("acceptance:\n");
        for criterion in record.request.acceptance_criteria.iter().take(10) {
            text.push_str(&format!("- {}\n", escape_xml(&bound(criterion, 500))));
        }
    }
    if let WorkState::Terminal { result, .. } = &record.state {
        if let Some(acceptance) = result.acceptance.as_ref() {
            text.push_str(&format!(
                "acceptanceStatus: {}\n",
                acceptance.report.status.as_str()
            ));
            for leaf in acceptance.report.leaves.iter().take(10) {
                text.push_str(&format!(
                    "- {} [{}]{}\n",
                    escape_xml(&bound(&leaf.criterion, 500)),
                    leaf.family.as_str(),
                    if leaf.checked {
                        if leaf.holds { "" } else { " (does not hold)" }
                    } else {
                        " (unverified)"
                    }
                ));
            }
        }
        if let WorkTerminal::Failed { error, .. } = &result.terminal {
            text.push_str(&format!(
                "terminalError: {}\n",
                escape_xml(&bound(error, 500))
            ));
        }
        text.push_str(&format!("evidenceCount: {}\n", result.evidence.len()));
    }
    text.push_str("</work-context>");
    text
}

fn bound(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut bounded: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    bounded.push_str("...");
    bounded
}

fn escape_xml(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_session_core::session_manager::SessionManager;

    #[test]
    fn focus_marker_round_trips_through_the_session_file() {
        let temp = tempfile::tempdir().expect("temp");
        let cwd = temp.path().to_string_lossy().into_owned();
        let mut manager = SessionManager::create(&cwd, Some(&cwd), None).expect("create");
        let file = manager
            .get_session_file()
            .expect("session file")
            .to_string();
        // 只有会话里已经有对话内容时才会真正创建文件（TS 的 `hasConversation` 门控）；
        // 先写一条消息，再写 focus 标记。
        manager
            .append_message(kiana_agent_core::types::AgentMessage::Standard(
                kiana_ai::types::Message::User(kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text("hello".to_string()),
                    timestamp: 1,
                }),
            ))
            .expect("message");
        manager
            .append_custom_entry(
                ACTIVE_WORK_CUSTOM_TYPE,
                Some(focus_marker_data(Some(WorkId(7)))),
            )
            .expect("append focus");
        drop(manager);

        let manager = SessionManager::open(&file, None, None).expect("reopen");
        assert_eq!(
            active_work_from_entries(&manager.get_entries()),
            Some(WorkId(7))
        );
    }

    #[test]
    fn clearing_the_focus_marker_and_corrupt_data_fail_closed() {
        let mut manager =
            SessionManager::create("/tmp", None, None).expect("create in-memory session");
        let absent = active_work_from_entries(&manager.get_entries());
        assert!(absent.is_none());

        manager
            .append_custom_entry(
                ACTIVE_WORK_CUSTOM_TYPE,
                Some(focus_marker_data(Some(WorkId(3)))),
            )
            .expect("focus");
        manager
            .append_custom_entry(ACTIVE_WORK_CUSTOM_TYPE, Some(focus_marker_data(None)))
            .expect("clear");
        assert!(active_work_from_entries(&manager.get_entries()).is_none());

        manager
            .append_custom_entry(
                ACTIVE_WORK_CUSTOM_TYPE,
                Some(serde_json::json!({"workId": "nope"})),
            )
            .expect("corrupt");
        assert!(
            active_work_from_entries(&manager.get_entries()).is_none(),
            "corrupt focus data must fail closed, not keep a stale Work"
        );
    }

    #[test]
    fn project_request_digest_is_stable_and_sensitive() {
        use kiana_agent_core::types::AgentMessage;
        use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};

        fn user(text: &str, timestamp: i64) -> AgentMessage {
            AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(text.to_string()),
                timestamp,
            }))
        }

        let messages = vec![user("hello", 1)];
        let tools = vec!["read".to_string()];
        let first = request_digest(&messages, &tools);
        assert_eq!(first, request_digest(&messages, &tools));
        let mut changed = messages.clone();
        changed.push(user("world", 2));
        assert_ne!(first, request_digest(&changed, &tools));
    }
}
