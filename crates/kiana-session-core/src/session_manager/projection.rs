//! Projects a chosen session branch into model context, a tree, or UI history.

use std::collections::HashSet;

use indexmap::IndexMap;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{JsonObject, JsonValue, Message};
use serde::{Deserialize, Serialize};

use super::projection_messages::project_context_entry;
use super::{CompactionEntry, ContextEditEntry, SessionEntry, js_to_string};

// ---------------------------------------------------------------------------
// 投影
// ---------------------------------------------------------------------------

/// `SessionTreeNode`。
///
/// TS: `session-manager.ts#SessionTreeNode`
#[derive(Debug, Clone, PartialEq)]
pub struct SessionTreeNode {
    /// 条目。
    pub entry: SessionEntry,
    /// 子节点。
    pub children: Vec<SessionTreeNode>,
    /// 解析后的标签。
    pub label: Option<String>,
    /// 最近一次标签变更的时间戳。
    ///
    /// 来自 label 条目的原始 `timestamp` 值并按 JS `String(value)` 转换（`null` → `"null"`、
    /// 数字按 JS 数字格式）；来源条目没有 `timestamp` 时为 `None`。
    pub label_timestamp: Option<String>,
}

impl Drop for SessionTreeNode {
    fn drop(&mut self) {
        // 深树不能用递归 Drop（显式栈，与 getTree 的构建方式对应）。
        let mut stack: Vec<SessionTreeNode> = std::mem::take(&mut self.children);
        while let Some(mut node) = stack.pop() {
            stack.extend(std::mem::take(&mut node.children));
        }
    }
}

/// 投影来源条目与它贡献的模型消息。
///
/// TS: `session-manager.ts#ProjectedSessionEntry`
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedSessionEntry {
    /// 拥有该投影贡献的原始条目。
    pub source_entry: SessionEntry,
    /// 编辑后的模型可见消息。
    pub messages: Vec<AgentMessage>,
}

/// `{ provider, modelId }`。
///
/// TS: `session-manager.ts#SessionContext.model`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRef {
    /// provider id。
    pub provider: String,
    /// model id。
    #[serde(rename = "modelId")]
    pub model_id: String,
}

/// 会话投影。
///
/// TS: `session-manager.ts#SessionProjection`
#[derive(Debug, Clone, PartialEq)]
pub struct SessionProjection {
    /// 逐来源条目的投影。
    pub entries: Vec<ProjectedSessionEntry>,
    /// 展平后的模型消息。
    pub messages: Vec<AgentMessage>,
    /// 生效的 thinking level。
    pub thinking_level: String,
    /// 生效的模型。
    pub model: Option<ModelRef>,
}

/// 会话上下文（投影的消息 + 设置）。
///
/// TS: `session-manager.ts#SessionContext`
#[derive(Debug, Clone, PartialEq)]
pub struct SessionContext {
    /// 模型消息。
    pub messages: Vec<AgentMessage>,
    /// 生效的 thinking level。
    pub thinking_level: String,
    /// 生效的模型。
    pub model: Option<ModelRef>,
}

/// `leafId` 的三种状态：省略（undefined，回退到最后一个条目）、`null`（空路径）、具体 id。
///
/// TS: `session-manager.ts#buildSessionPath` 的 `leafId?: string | null`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LeafId<'a> {
    /// `leafId === undefined`：使用最后一个条目。
    #[default]
    Unspecified,
    /// `leafId === null`：路径为空。
    Null,
    /// 具体条目 id（找不到时回退到最后一个条目）。
    Id(&'a str),
}

impl<'a> From<&'a str> for LeafId<'a> {
    fn from(id: &'a str) -> Self {
        LeafId::Id(id)
    }
}

/// `buildEntryIndex(entries, byId?)`。
///
/// 本函数实际对应 TS 的 `buildSessionPath`；开头引用的名字是它复用 `by_id` 的那一步。
/// 从 leaf 回溯到 root，返回 root→leaf 顺序的路径。`leaf_id` 语义：`Null`
/// 直接返回空路径；具体 id 找不到、或 id 为空串时回退到 `entries` 的最后一条；
/// `Unspecified` 同样回退到最后一条。`by_id` 传入时直接复用（同 id 后者覆盖），否则现场
/// 建索引。父链遇到缺失、空串或重复 id 即停止，返回已收集的路径。
fn build_session_path<'a>(
    entries: &'a [SessionEntry],
    leaf_id: LeafId<'_>,
    by_id: Option<&'a IndexMap<String, SessionEntry>>,
) -> Vec<&'a SessionEntry> {
    if let Some(index) = by_id {
        return indexed_session_path(|| entries.last(), leaf_id, |id| index.get(id));
    }
    let index: IndexMap<_, _> = entries.iter().map(|entry| (entry.id(), entry)).collect();
    indexed_session_path(|| entries.last(), leaf_id, |id| index.get(id).copied())
}

fn indexed_session_path<'a>(
    last: impl FnOnce() -> Option<&'a SessionEntry>,
    leaf_id: LeafId<'_>,
    lookup: impl Fn(&str) -> Option<&'a SessionEntry>,
) -> Vec<&'a SessionEntry> {
    let leaf = match leaf_id {
        LeafId::Null => return Vec::new(),
        LeafId::Id(id) if !id.is_empty() => lookup(id).or_else(last),
        _ => last(),
    };
    let mut path: Vec<_> = walk_parent_chain_with(leaf, lookup).collect();
    path.reverse();
    path
}

/// 从 leaf 向根迭代，每个 id 最多访问一次。
pub(super) fn walk_parent_chain<'a>(
    current: Option<&'a SessionEntry>,
    index: &'a IndexMap<String, SessionEntry>,
) -> impl Iterator<Item = &'a SessionEntry> {
    walk_parent_chain_with(current, move |id| index.get(id))
}

fn walk_parent_chain_with<'a>(
    mut current: Option<&'a SessionEntry>,
    lookup: impl Fn(&str) -> Option<&'a SessionEntry>,
) -> impl Iterator<Item = &'a SessionEntry> {
    let mut seen: HashSet<&str> = HashSet::new();
    std::iter::from_fn(move || {
        let entry = current.take()?;
        if !seen.insert(entry.id()) {
            return None;
        }
        current = entry
            .parent_id()
            .filter(|id| !id.is_empty())
            .and_then(&lookup);
        Some(entry)
    })
}

/// `getSessionContextSettings(path)`。
///
/// 顺序扫描整条路径，后出现的设置覆盖先前的：`thinking_level_change` 改 thinking level，
/// `model_change` 与 assistant 消息（含宽松解析得到的 `Custom`）改 model。路径为空时返回
/// `("off", None)`。
///
/// TS 直接读取 `entry.message.role` 与 `.provider`/`.model`；宽松解析成
/// `AgentMessage::Custom` 的 assistant 消息同样参与模型推导。
fn get_session_context_settings(path: &[&SessionEntry]) -> (String, Option<ModelRef>) {
    let mut thinking_level = "off".to_string();
    let mut model: Option<ModelRef> = None;
    for entry in path {
        match entry {
            SessionEntry::ThinkingLevelChange(entry) => {
                thinking_level = entry.thinking_level.clone();
            }
            SessionEntry::ModelChange(entry) => {
                model = Some(ModelRef {
                    provider: entry.provider.clone(),
                    model_id: entry.model_id.clone(),
                });
            }
            SessionEntry::Message(entry) => {
                let Some((provider, model_id)) = assistant_model_ref(&entry.message) else {
                    continue;
                };
                model = Some(ModelRef { provider, model_id });
            }
            _ => {}
        }
    }
    (thinking_level, model)
}

/// 消息是 assistant 时返回 `{provider, model}`（TS 的 `entry.message.role === "assistant"`
/// 分支）；否则 `None`。`Custom` 消息缺 `provider`/`model` 时得到空串（对应 TS 读取
/// `undefined` 属性后参与模板/对象构造），不会返回 `None`。
fn assistant_model_ref(message: &AgentMessage) -> Option<(String, String)> {
    if message.role() != "assistant" {
        return None;
    }
    match message {
        AgentMessage::Standard(Message::Assistant(assistant)) => {
            Some((assistant.provider.clone(), assistant.model.clone()))
        }
        AgentMessage::Custom(object) => Some((
            json_field_string(object, "provider"),
            json_field_string(object, "model"),
        )),
        _ => None,
    }
}

/// 从原始对象读取字段并按 JS 语义转成字符串（缺省 → 空串）。
pub(crate) fn json_field_string(object: &JsonObject, key: &str) -> String {
    match object.get(key) {
        Some(JsonValue::String(text)) => text.clone(),
        Some(value) => js_to_string(Some(value)),
        None => String::new(),
    }
}

/// `entry.type === "compaction"` 的 `firstKeptEntryId`。
///
/// TS 直接读原始对象；typed 视图无法解析的 compaction（[`SessionEntry::Unknown`]）同样按
/// 原始字段参与上下文裁剪。非字符串值不会等于任何字符串条目 id，返回 `None`。
fn entry_first_kept_entry_id(entry: &SessionEntry) -> Option<String> {
    match entry {
        // TS 用严格相等比较原始值：非字符串的 `firstKeptEntryId` 不可能等于字符串条目 id。
        SessionEntry::Compaction(compaction) => match &compaction.raw_entry {
            Some(raw) => raw
                .get("firstKeptEntryId")
                .and_then(JsonValue::as_str)
                .map(str::to_string),
            None => Some(compaction.first_kept_entry_id.clone()),
        },
        SessionEntry::Unknown(object) if entry.kind() == "compaction" => object
            .get("firstKeptEntryId")
            .and_then(JsonValue::as_str)
            .map(str::to_string),
        _ => None,
    }
}

/// `buildContextEntries(entries, leafId?, byId?)`。
///
/// 无 compaction 时返回完整路径。有 compaction 时：
/// 1. 取路径上**最后一条** compaction 作为结果第一项（它是唯一被当作压缩检查点的一项；
///    更早的 compaction 若落在保留区内仍会作为普通条目保留）；
/// 2. 从它的 `firstKeptEntryId` 起、到该 compaction 之前，按原顺序保留条目，并跳过
///    system 消息（含宽松解析成 `AgentMessage::Custom` 的 system 消息）；
/// 3. 追加该 compaction 之后的全部条目。
///
/// 若 `firstKeptEntryId` 缺失/非字符串、找不到对应条目，`found_first_kept` 永远为 false，
/// 压缩前的条目会全部丢弃。`by_id` 用于判定“这条 compaction 在路径中的位置”。
///
/// TS: `session-manager.ts#buildContextEntries`
pub fn build_context_entries(
    entries: &[SessionEntry],
    leaf_id: LeafId<'_>,
    by_id: Option<&IndexMap<String, SessionEntry>>,
) -> Vec<SessionEntry> {
    context_entries_for_path(build_session_path(entries, leaf_id, by_id))
        .into_iter()
        .cloned()
        .collect()
}

pub(super) fn build_indexed_context_entries<'a>(
    last: impl FnOnce() -> Option<&'a SessionEntry>,
    leaf_id: LeafId<'_>,
    by_id: &'a IndexMap<String, SessionEntry>,
) -> Vec<SessionEntry> {
    context_entries_for_path(indexed_session_path(last, leaf_id, |id| by_id.get(id)))
        .into_iter()
        .cloned()
        .collect()
}

fn context_entries_for_path(path: Vec<&SessionEntry>) -> Vec<&SessionEntry> {
    // 无法 typed 解析的 compaction 条目同样参与。
    let Some(compaction_index) = path.iter().rposition(|entry| entry.kind() == "compaction") else {
        return path;
    };
    let compaction = path[compaction_index];
    let first_kept_entry_id = entry_first_kept_entry_id(compaction);

    // 结果固定以 compaction 自身开头；随后是保留区与压缩后的全部条目。
    let mut context_entries = vec![compaction];
    let retained = retained_requests(compaction, &path[..compaction_index]);
    let mut found_first_kept = false;
    for &entry in &path[..compaction_index] {
        if Some(entry.id()) == first_kept_entry_id.as_deref() {
            found_first_kept = true;
        }
        // TS 在原始对象上判断 `entry.message.role === "system"`：宽松解析成
        // `AgentMessage::Custom` 的 system 消息（如 `content: null`）同样要跳过。
        let is_system_message = matches!(
            entry,
            SessionEntry::Message(message_entry) if message_entry.message.role() == "system"
        );
        if (found_first_kept && !is_system_message) || retained.contains(entry.id()) {
            context_entries.push(entry);
        }
    }
    context_entries.extend_from_slice(&path[compaction_index + 1..]);
    context_entries
}

/// A local compaction may keep recent requests separately from the normal
/// suffix. Never follow a pointer to a different branch, tool, or edited user
/// message. In particular a prior redaction must not be undone by compaction.
fn retained_requests<'a>(
    compaction: &SessionEntry,
    branch: &[&'a SessionEntry],
) -> HashSet<&'a str> {
    let SessionEntry::Compaction(c) = compaction else {
        return HashSet::new();
    };
    let Some(ids) = c
        .details
        .as_ref()
        .and_then(|d| d.get("keptUserEntryIds"))
        .and_then(JsonValue::as_array)
    else {
        return HashSet::new();
    };
    let mut wanted: HashSet<_> = ids.iter().take(3).filter_map(JsonValue::as_str).collect();
    for &e in branch {
        if let SessionEntry::ContextEdit(edit) = e {
            wanted.remove(edit.target_id.as_str());
        }
    }
    branch
        .iter()
        .copied()
        .filter(|e| wanted.contains(e.id()) && e.message().is_some_and(|m| m.role() == "user"))
        .map(|entry| entry.id())
        .collect()
}

/// `buildSessionProjection(entries, leafId?, byId?)`。
///
/// 执行顺序：
/// 1. 完整路径（不裁剪）推导 thinking level 与 model，压缩不应改变当前设置；
/// 2. 压缩感知的 context entries 按出现顺序收集 `context_edit`，同一 `targetId` 后者
///    覆盖前者；
/// 3. 有 compaction 时第 0 项是最新 compaction；无 compaction 时 `build_context_entries`
///    直接返回完整路径，第 0 项就是路径的首个普通条目。`index > 0` 的 compaction 不贡献
///    消息——较早的压缩条目可能因 `firstKeptEntryId` 落在更早区间而残留在保留区，其
///    summary 已被更新的压缩吸收（TS 源码在该分支有同样的说明）；
/// 4. 每个条目经 `project_context_entry` 生成消息，最后按顺序展平。
///
/// `entries` 保留来源条目（投影/调试/渲染用），`messages` 是展平后的最终 LLM 输入。
///
/// TS: `session-manager.ts#buildSessionProjection`
pub fn build_session_projection(
    entries: &[SessionEntry],
    leaf_id: LeafId<'_>,
    by_id: Option<&IndexMap<String, SessionEntry>>,
) -> SessionProjection {
    project_session_path(build_session_path(entries, leaf_id, by_id))
}

pub(super) fn build_indexed_session_projection<'a>(
    last: impl FnOnce() -> Option<&'a SessionEntry>,
    leaf_id: LeafId<'_>,
    by_id: &'a IndexMap<String, SessionEntry>,
) -> SessionProjection {
    project_session_path(indexed_session_path(last, leaf_id, |id| by_id.get(id)))
}

fn project_session_path(path: Vec<&SessionEntry>) -> SessionProjection {
    // 设置从完整路径推导：压缩裁剪只影响模型消息，不应改变当前生效的模型/thinking。
    let (thinking_level, model) = get_session_context_settings(&path);
    let context_entries = context_entries_for_path(path);
    let mut edits: IndexMap<&str, &ContextEditEntry> = IndexMap::new();
    // 同 targetId 后出现的编辑覆盖先前的（对应 TS 的 `Map.set`）。
    for &entry in &context_entries {
        if let SessionEntry::ContextEdit(edit) = entry {
            edits.insert(edit.target_id.as_str(), edit);
        }
    }
    let projected_entries: Vec<ProjectedSessionEntry> = context_entries
        .into_iter()
        .enumerate()
        .map(|(index, source_entry)| {
            let messages = if source_entry.kind() == "compaction" && index > 0 {
                Vec::new()
            } else {
                project_context_entry(source_entry, edits.get(source_entry.id()).copied())
            };
            ProjectedSessionEntry {
                source_entry: source_entry.clone(),
                messages,
            }
        })
        .collect();
    let messages = projected_entries
        .iter()
        .flat_map(|entry| entry.messages.iter().cloned())
        .collect();
    SessionProjection {
        entries: projected_entries,
        messages,
        thinking_level,
        model,
    }
}

/// Extend a unique cached projection by one message on the same branch.
pub(super) fn append_projected_message(projection: &mut SessionProjection, entry: &SessionEntry) {
    // A loaded edit can target a message whose ID was not in the file yet.
    let edit = projection
        .entries
        .iter()
        .rev()
        .find_map(|prior| match &prior.source_entry {
            SessionEntry::ContextEdit(edit) if edit.target_id == entry.id() => Some(edit),
            _ => None,
        });
    let messages = project_context_entry(entry, edit);
    projection.messages.extend(messages.iter().cloned());
    projection.entries.push(ProjectedSessionEntry {
        source_entry: entry.clone(),
        messages,
    });
    if let Some((provider, model_id)) = entry.message().and_then(assistant_model_ref) {
        projection.model = Some(ModelRef { provider, model_id });
    }
}

/// `buildSessionContext(entries, leafId?, byId?)`。
///
/// 等价于调用 [`build_session_projection`] 后只取 `messages`/`thinking_level`/`model`；
/// 需要每条消息的来源条目时用投影结果。
///
/// TS: `session-manager.ts#buildSessionContext`
pub fn build_session_context(
    entries: &[SessionEntry],
    leaf_id: LeafId<'_>,
    by_id: Option<&IndexMap<String, SessionEntry>>,
) -> SessionContext {
    let projection = build_session_projection(entries, leaf_id, by_id);
    SessionContext {
        messages: projection.messages,
        thinking_level: projection.thinking_level,
        model: projection.model,
    }
}

/// `getLatestCompactionEntry(entries)`。
///
/// TS 只判断 `entry.type === "compaction"`，不校验字段；[`CompactionEntry`] 的字段反序列化
/// 因此是宽松的（不合法的 `summary`/`tokensBefore`/`usage`/`systemMessage` 等不会让条目
/// 退化为 [`SessionEntry::Unknown`]）。仅 `id`/`parentId`/`timestamp` 这些树结构字段仍是
/// 严格类型，畸形值仍会落到 `Unknown`（公开返回类型无法表示它们）。
///
/// 注意与 [`build_context_entries`] 的差异：后者按 `kind()` 判定，`Unknown` 的 compaction
/// 也参与裁剪；本函数只认能解析成 [`CompactionEntry`] 的条目——遇到畸形 compaction 会跳过
/// 并继续向前找，只有全部 compaction 都无法解析时才返回 `None`（TS 直接返回最近的
/// `type === "compaction"` 原始条目，这是 Rust 的能力边界差异）。
///
/// TS: `session-manager.ts#getLatestCompactionEntry`
pub fn get_latest_compaction_entry(entries: &[SessionEntry]) -> Option<&CompactionEntry> {
    for entry in entries.iter().rev() {
        if let SessionEntry::Compaction(compaction) = entry {
            return Some(compaction);
        }
    }
    None
}
