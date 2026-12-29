//! 会话要求清单：只追加的 `kiana.requirement` 自定义条目、折叠、压缩/更正 overlay 与 `/requirements` 命令。
//!
//! 要求条目是 `SessionEntry::Custom`，不进入 LLM 投影与压缩摘要，压缩裁剪不会删除分支上的
//! 自定义条目。状态完全由当前分支折叠得到，不新增 `SessionEntry` 变体，也不改变会话文件版本。
//!
//! 普通未压缩会话不在请求里注入任何清单消息，以保持提示词前缀稳定；只有最新压缩边界和
//! 压缩后的更正位置会附加临时 overlay（标准 user 消息，不写盘、不参与摘要）。

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    Message, TextContent, TextKind, UserContent, UserContentBlock, UserMessage, UserRole,
};
use kiana_ext_api::events::InputSource;
use kiana_session_core::session_manager::{SessionEntry, SessionProjection};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AgentSession;
use crate::panel_commands::sanitize_status_text;

/// 要求条目的 `customType`。
pub const REQUIREMENT_ENTRY: &str = "kiana.requirement";
/// 要求条目数据的 `schemaVersion`。
pub const SCHEMA_VERSION: u64 = 1;
/// `/requirements` 的用法错误文本。
pub const REQUIREMENTS_COMMAND_USAGE: &str = "Usage: /requirements [--json | correct <id> <text>]";

const OVERLAY_CLOSE: &str = "</kiana-requirements>";

/// 要求条目的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequirementSource {
    /// 用户在交互或 RPC 入口直接提出的要求。
    User,
    /// 定时任务轮次。
    Scheduled,
    /// 系统触发轮次（扩展、后台通知、结构化输出提醒等）。
    System,
}

impl RequirementSource {
    /// 按 `PromptOptions.source` 推导默认来源：扩展来源算系统，其余算用户。
    pub fn from_input_source(source: Option<InputSource>) -> Self {
        match source {
            Some(InputSource::Extension) => Self::System,
            _ => Self::User,
        }
    }

    /// 持久化与协议输出使用的名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Scheduled => "scheduled",
            Self::System => "system",
        }
    }
}

/// 折叠后的一条要求（含更正关系）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequirementEntry {
    /// 条目 id。
    pub id: String,
    /// 条目 ISO 时间戳。
    pub timestamp: String,
    /// 来源。
    pub source: RequirementSource,
    /// 原文。
    pub text: String,
    /// 被本条目更正的旧条目 id；只有已生效的更正才有值。
    pub corrects: Option<String>,
    /// 更正本条的较新条目 id。
    pub superseded_by: Option<String>,
}

/// 当前分支上的要求清单（按分支顺序保留全部条目）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequirementList {
    entries: Vec<RequirementEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRequirement {
    schema_version: Option<u64>,
    source: Option<RequirementSource>,
    text: Option<String>,
    corrects: Option<String>,
}

impl RequirementList {
    /// 折叠整条分支上的 `kiana.requirement` 条目。
    pub fn fold(branch: &[SessionEntry]) -> Self {
        fold_prefix(branch, branch.len())
    }

    /// 全部条目（含已更正旧条目、定时任务与系统记录）。
    pub fn entries(&self) -> &[RequirementEntry] {
        &self.entries
    }

    /// 按条目 id 查找。
    pub fn get(&self, id: &str) -> Option<&RequirementEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// 当前生效的用户要求（`source == User` 且尚未被更正）。
    pub fn active_user_requirements(&self) -> Vec<RequirementEntry> {
        self.entries
            .iter()
            .filter(|entry| {
                entry.source == RequirementSource::User && entry.superseded_by.is_none()
            })
            .cloned()
            .collect()
    }

    /// 清单是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 折叠 `branch[..end_exclusive]` 上的要求条目；overlay 用它取得截至压缩/更正点的快照。
pub(crate) fn fold_prefix(branch: &[SessionEntry], end_exclusive: usize) -> RequirementList {
    let mut entries: Vec<RequirementEntry> = Vec::new();
    for entry in branch.iter().take(end_exclusive) {
        let SessionEntry::Custom(custom) = entry else {
            continue;
        };
        if custom.custom_type != REQUIREMENT_ENTRY {
            continue;
        }
        let Some(raw) = parse_entry_data(&custom.id, custom.data.as_ref()) else {
            continue;
        };
        let Some(source) = raw.source else {
            warn_entry(&custom.id, "missing source");
            continue;
        };
        let mut requirement = RequirementEntry {
            id: custom.id.clone(),
            timestamp: custom.timestamp.clone(),
            source,
            text: raw.text.unwrap_or_default(),
            corrects: None,
            superseded_by: None,
        };
        if let Some(target_id) = raw.corrects.as_deref() {
            if source != RequirementSource::User {
                warn_entry(
                    &custom.id,
                    "only user requirements can correct another entry",
                );
            } else if let Some(target) = entries.iter_mut().find(|existing| {
                existing.id == target_id && existing.source == RequirementSource::User
            }) {
                if target.superseded_by.is_some() {
                    warn_entry(&custom.id, "target requirement was already corrected");
                } else {
                    target.superseded_by = Some(requirement.id.clone());
                    requirement.corrects = Some(target_id.to_string());
                }
            } else {
                warn_entry(
                    &custom.id,
                    "corrects target not found or not a user requirement",
                );
            }
        }
        entries.push(requirement);
    }
    RequirementList { entries }
}

fn parse_entry_data(id: &str, data: Option<&Value>) -> Option<RawRequirement> {
    let Some(data) = data else {
        warn_entry(id, "missing data");
        return None;
    };
    let raw: RawRequirement = match serde_json::from_value(data.clone()) {
        Ok(raw) => raw,
        Err(error) => {
            warn_entry(id, &format!("invalid data: {error}"));
            return None;
        }
    };
    if raw.schema_version != Some(SCHEMA_VERSION) {
        warn_entry(id, "unsupported schemaVersion");
        return None;
    }
    if raw
        .text
        .as_deref()
        .is_none_or(|text| text.trim().is_empty())
    {
        warn_entry(id, "empty text");
        return None;
    }
    Some(raw)
}

fn warn_entry(id: &str, reason: &str) {
    kiana_core::tracing::warn!(
        target: "kiana::requirements",
        "skipping or ignoring requirement entry {id}: {reason}"
    );
}

/// 把要求数据编码成落盘一致的 `kiana-json` 值。
pub(crate) fn encode_requirement_data(
    text: &str,
    source: RequirementSource,
    corrects: Option<&str>,
) -> Result<Value, String> {
    let mut data = json!({
        "schemaVersion": SCHEMA_VERSION,
        "source": source.as_str(),
        "text": text,
    });
    if let Some(corrects) = corrects {
        data["corrects"] = json!(corrects);
    }
    kiana_json::parse(&kiana_json::stringify(&kiana_json::sort_js_keys(&data)))
        .map_err(|error| format!("failed to encode requirement: {error}"))
}

/// 在会话投影的新副本上重建要求 overlay；不推测非投影消息的来源。
/// 若输入与重建结果完全相同则保持幂等；无法区分的同文消息始终保留。
pub fn apply_overlays(
    messages: &mut Vec<AgentMessage>,
    branch: &[SessionEntry],
    projection: &SessionProjection,
) {
    if *messages == projection.messages || !is_rebuilt_overlay_result(messages, branch, projection)
    {
        insert_overlays(messages, branch, projection);
    }
}

// Trial removals never affect the input. A complete round trip checks both
// content and insertion positions, including messages outside the projection.
fn is_rebuilt_overlay_result(
    messages: &[AgentMessage],
    branch: &[SessionEntry],
    projection: &SessionProjection,
) -> bool {
    let mut candidate = messages.to_vec();
    let mut index = 0;
    while index < candidate.len() {
        let possible = matches!(&candidate[index], AgentMessage::Standard(Message::User(user))
            if user.timestamp == 0 && kiana_ai::utils::text::content_text_user_content(&user.content, "").starts_with("<kiana-requirements version=\"1\" kind=\""));
        if possible {
            let removed = candidate.remove(index);
            let mut rebuilt = candidate.clone();
            insert_overlays(&mut rebuilt, branch, projection);
            if rebuilt == messages {
                return true;
            }
            // Keep trying later candidates. No trial removal is ever applied to input.
            drop(removed);
            continue;
        }
        index += 1;
    }
    false
}

/// 生产请求每次从干净的会话投影构造，因此只插入一次，不识别或删除用户消息。
pub(crate) fn insert_overlays(
    messages: &mut Vec<AgentMessage>,
    branch: &[SessionEntry],
    projection: &SessionProjection,
) {
    let mut base = std::mem::take(messages);
    let list = RequirementList::fold(branch);
    if list.is_empty() {
        *messages = base;
        return;
    }
    let latest_compaction = branch
        .iter()
        .rposition(|entry| entry.kind() == "compaction");
    let mut inserts: Vec<(usize, usize, String)> = Vec::new();
    if let Some(compaction_index) = latest_compaction {
        let snapshot = fold_prefix(branch, compaction_index + 1);
        if !snapshot.is_empty() {
            let at = base
                .iter()
                .position(|message| message.role() == "compactionSummary")
                .map_or(base.len(), |index| index + 1);
            inserts.push((at, 0, render_overlay("compaction", &snapshot)));
        }
    }
    let start = latest_compaction.map_or(0, |index| index + 1);
    let branch_indexes = requirement_branch_indexes(branch);
    let mut corrections = std::collections::BTreeMap::new();
    for entry in list
        .entries()
        .iter()
        .filter(|entry| entry.source == RequirementSource::User && entry.corrects.is_some())
    {
        let Some(&branch_index) = branch_indexes.get(entry.id.as_str()) else {
            continue;
        };
        if branch_index < start {
            continue;
        }
        let at = correction_anchor_index(&base, branch, projection, &entry.id);
        corrections.insert(at, branch_index);
    }
    for (at, branch_index) in corrections {
        let snapshot = fold_prefix(branch, branch_index + 1);
        inserts.push((at, 1, render_overlay("correction", &snapshot)));
    }
    if inserts.is_empty() {
        *messages = base;
        return;
    }
    inserts.sort_by_key(|(at, order, _)| (*at, *order));
    let mut rebuilt = Vec::with_capacity(base.len() + inserts.len());
    let mut pending = inserts.into_iter().peekable();
    for (index, message) in base.drain(..).enumerate() {
        while pending.peek().is_some_and(|(at, _, _)| *at <= index) {
            if let Some((_, _, text)) = pending.next() {
                rebuilt.push(overlay_message(&text));
            }
        }
        rebuilt.push(message);
    }
    for (_, _, text) in pending {
        rebuilt.push(overlay_message(&text));
    }
    *messages = rebuilt;
}

fn requirement_branch_indexes(branch: &[SessionEntry]) -> std::collections::HashMap<&str, usize> {
    branch
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| match entry {
            SessionEntry::Custom(custom) if custom.custom_type == REQUIREMENT_ENTRY => {
                Some((custom.id.as_str(), index))
            }
            _ => None,
        })
        .collect()
}

/// 在投影中找更正条目之前最后一条已投影消息，并定位它在请求消息中的位置。
fn correction_anchor_index(
    base: &[AgentMessage],
    branch: &[SessionEntry],
    projection: &SessionProjection,
    correction_id: &str,
) -> usize {
    let fallback = base
        .iter()
        .take_while(|message| message.role() == "system")
        .count();
    let Some(position) = projection
        .entries
        .iter()
        .position(|entry| entry.source_entry.id() == correction_id)
    else {
        return fallback;
    };
    let anchor = projection.entries[..position]
        .iter()
        .rev()
        .find_map(|entry| entry.messages.last());
    let Some(anchor) = anchor else {
        return fallback;
    };
    let key = message_key(anchor);
    base.iter()
        .position(|message| message_key(message) == key)
        .map_or(fallback, |index| index + 1)
}

/// 与 `agent_session::helpers::message_key` 相同的消息稳定键。
fn message_key(message: &AgentMessage) -> String {
    serde_json::to_value(message)
        .map(|value| kiana_json::js_object::stringify(&value))
        .unwrap_or_default()
}

fn overlay_message(text: &str) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Blocks(vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.to_string(),
            text_signature: None,
        })]),
        timestamp: 0,
    }))
}

fn render_overlay(kind: &str, list: &RequirementList) -> String {
    let intro = if kind == "correction" {
        "用户在此处更正了要求；以下为截至该次更正的要求清单；若后续还有更新的清单，以更靠后的清单为准。"
    } else {
        "截至最近一次上下文压缩的要求清单（不参与摘要）。"
    };
    let mut lines = vec![
        format!("<kiana-requirements version=\"1\" kind=\"{kind}\">"),
        intro.to_string(),
        "完成前逐条核对当前生效的用户要求；已更正旧条目仅保留历史，按新条目执行；定时任务和系统条目不是用户要求。".to_string(),
        String::new(),
    ];
    let active: Vec<&RequirementEntry> = list
        .entries
        .iter()
        .filter(|entry| entry.source == RequirementSource::User && entry.superseded_by.is_none())
        .collect();
    if active.is_empty() {
        lines.push("当前生效的用户要求：无".to_string());
    } else {
        lines.push("当前生效的用户要求：".to_string());
        for entry in active {
            lines.push(format!(
                "[用户] {} ({}): {}",
                entry.timestamp, entry.id, entry.text
            ));
        }
    }
    lines.push(String::new());
    lines.push("历史与系统记录（不是当前用户要求）：".to_string());
    let history: Vec<&RequirementEntry> = list
        .entries
        .iter()
        .filter(|entry| !(entry.source == RequirementSource::User && entry.superseded_by.is_none()))
        .collect();
    if history.is_empty() {
        lines.push("无".to_string());
    } else {
        for entry in history {
            match entry.source {
                RequirementSource::User => {
                    let new_id = entry.superseded_by.as_deref().unwrap_or_default();
                    lines.push(format!(
                        "[用户·已被 {new_id} 更正] {} ({}): {}",
                        entry.timestamp, entry.id, entry.text
                    ));
                }
                RequirementSource::Scheduled => lines.push(format!(
                    "[定时任务] {} ({}): {}",
                    entry.timestamp, entry.id, entry.text
                )),
                RequirementSource::System => lines.push(format!(
                    "[系统] {} ({}): {}",
                    entry.timestamp, entry.id, entry.text
                )),
            }
        }
    }
    lines.push(OVERLAY_CLOSE.to_string());
    lines.join("\n")
}

/// 执行 `/requirements` 命令（本地处理，不进模型请求）。
pub fn execute_command(session: &AgentSession, args: &str) -> Result<String, String> {
    let args = args.trim();
    let (name, rest) = match args.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (args, ""),
    };
    match name {
        "" if rest.is_empty() => Ok(format_text(&session.requirement_list())),
        "--json" if rest.is_empty() => Ok(format_json(&session.requirement_list())),
        "correct" => {
            let (id, text) = match rest.split_once(char::is_whitespace) {
                Some((id, text)) => (id.trim(), text.trim()),
                None => ("", ""),
            };
            if id.is_empty() || text.is_empty() {
                return Err(REQUIREMENTS_COMMAND_USAGE.to_string());
            }
            let new_id = session.correct_requirement(id, text)?;
            Ok(format!("Corrected requirement {id} with {new_id}."))
        }
        _ => Err(REQUIREMENTS_COMMAND_USAGE.to_string()),
    }
}

/// `/requirements` 的文本输出。
pub fn format_text(list: &RequirementList) -> String {
    let mut lines = vec!["Active user requirements".to_string()];
    let active: Vec<&RequirementEntry> = list
        .entries
        .iter()
        .filter(|entry| entry.source == RequirementSource::User && entry.superseded_by.is_none())
        .collect();
    if active.is_empty() {
        lines.push("  (none)".to_string());
    } else {
        for entry in active {
            lines.push(format!(
                "  {}  {}  {}",
                sanitize_status_text(&entry.id),
                sanitize_status_text(&entry.timestamp),
                sanitize_status_text(&entry.text)
            ));
        }
    }
    lines.push("History (not active)".to_string());
    let history: Vec<&RequirementEntry> = list
        .entries
        .iter()
        .filter(|entry| !(entry.source == RequirementSource::User && entry.superseded_by.is_none()))
        .collect();
    if history.is_empty() {
        lines.push("  (none)".to_string());
    } else {
        for entry in history {
            let note = match entry.source {
                RequirementSource::User => entry
                    .superseded_by
                    .as_deref()
                    .map(|new_id| format!("  (superseded by {})", sanitize_status_text(new_id)))
                    .unwrap_or_default(),
                RequirementSource::Scheduled => "  (scheduled; not a user requirement)".to_string(),
                RequirementSource::System => "  (system; not a user requirement)".to_string(),
            };
            lines.push(format!(
                "  {}  {}  {}{note}",
                sanitize_status_text(&entry.id),
                sanitize_status_text(&entry.timestamp),
                sanitize_status_text(&entry.text)
            ));
        }
    }
    lines.push(
        "New and old entries are both kept; check against active user requirements.".to_string(),
    );
    lines.join("\n")
}

/// `/requirements --json` 的输出（使用 `kiana-json` 的 `JSON.stringify` 语义）。
pub fn format_json(list: &RequirementList) -> String {
    let entries: Vec<Value> = list
        .entries
        .iter()
        .map(|entry| {
            let mut value = json!({
                "id": entry.id,
                "timestamp": entry.timestamp,
                "source": entry.source.as_str(),
                "text": entry.text,
                "active": entry.source == RequirementSource::User && entry.superseded_by.is_none(),
            });
            if let Some(corrects) = &entry.corrects {
                value["corrects"] = json!(corrects);
            }
            if let Some(superseded_by) = &entry.superseded_by {
                value["supersededBy"] = json!(superseded_by);
            }
            value
        })
        .collect();
    let active_ids: Vec<&str> = list
        .entries
        .iter()
        .filter(|entry| entry.source == RequirementSource::User && entry.superseded_by.is_none())
        .map(|entry| entry.id.as_str())
        .collect();
    let value = json!({
        "schemaVersion": SCHEMA_VERSION,
        "entries": entries,
        "activeUserRequirementIds": active_ids,
    });
    kiana_json::js_object::stringify(&value)
}
