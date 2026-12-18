//! Agent、PM Home 和当前 Work 的请求级上下文投影与版本记录。
//!
//! 切换范围只接受用户明确导航或 SDK 写入的焦点标记。解析“继续”时由
//! Personal PM 检查项目归属和歧义。工具输出不能替用户变更焦点。
//! 对应契约见 docs/wiki/15-personal-pm-and-work-architecture.md。
//!
//! - custom entry 不进入 LLM 上下文，只作为历史归属的分界标记：两个 focus 标记之间
//!   的消息属于对应 Work。请求时只投影“当前 Work 的片段 + 第一个标记之前的公共
//!   基线 + system/compaction 条目”，其它 Work 的片段只从**请求副本**移除。
//! - PM Home 单独维护跨项目的前台对话与压缩摘要，不作为某个 Work 或 Agent 的基线。
//! - 保留持久化历史。显式退出 Work 后只选公共基线及无焦点片段，LegacyChat
//!   才使用全局上下文。没有主动选择时还要检查强制聚焦策略。
//! - 标记丢失、所属关系异常或账本不可读会触发作用域检查。默认拒绝请求，
//!   用户显式允许降级时才回退到完整投影。具体规则见 `projection` 模块。
//!
//! 压缩：活动 Work 下写 `kiana.work.context_checkpoint` custom entry（I11），
//! 只覆盖该 Work 的请求视图；LegacyChat 仍写全局 compaction。

mod home;
mod project;
mod projection;
use home::home_marker;
pub(crate) use home::{home_attachment, home_checkpoint_uid, personal_home};
pub use project::ProjectBlocker;
pub(crate) use project::{ANSWER_ENTRY, ProjectReport, open_question, project_report};

pub use projection::{
    resolve_scope, scope_projection_with_history, scope_projection_with_history_for,
};
pub(crate) use projection::{resolve_scope_with_current, scope_projection_with_uid};

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::JsonValue;
use kiana_session_core::session_manager::{SessionEntry, SessionManager, SessionProjection};
use serde::{Deserialize, Serialize};

use crate::subagent::work_store::WorkHeader;
use crate::subagent::{WorkId, WorkRecord, WorkState, WorkTerminal};

/// active Work 标记的 custom entry 类型。
pub const ACTIVE_WORK_CUSTOM_TYPE: &str = "kiana.work.focus";

/// 显式 LegacyChat 开关（用户确认跳过 WorkFocusRequired）。
pub const LEGACY_SCOPE_CUSTOM_TYPE: &str = "kiana.work.legacy";

/// Work-scoped 压缩 checkpoint 的 custom entry 类型。
///
/// 活动 Work 下压缩只写该条目，不写全局 `SessionEntry::Compaction`；replay 时只有
/// 匹配当前 Work 的最新 checkpoint 作为基线，其它 Work 的条目仍按归属过滤。
pub const WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE: &str = "kiana.work.context_checkpoint";

/// 上下文策略版本；策略变化时必须递增，revision 里如实记录。
pub const WORK_CONTEXT_POLICY_VERSION: u32 = 7;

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
    entries.iter().filter_map(focus_work_id).next_back()?
}

pub(crate) fn focus_work_uid(entry: &SessionEntry) -> Option<&str> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.custom_type != ACTIVE_WORK_CUSTOM_TYPE {
        return None;
    }
    custom
        .data
        .as_ref()?
        .get("workUid")?
        .as_str()
        .filter(|uid| !uid.trim().is_empty())
}

pub(crate) fn active_work_uid_from_entries(entries: &[SessionEntry]) -> Option<&str> {
    let entry = entries
        .iter()
        .rev()
        .find(|entry| focus_work_id(entry).is_some())?;
    focus_work_uid(entry)
}

/// `/work legacy on|off` 的 custom entry data。
pub fn legacy_marker_data(enabled: bool) -> JsonValue {
    serde_json::json!({"enabled": enabled})
}

/// 从分支读取最后一次显式 LegacyChat 开关。
pub fn legacy_mode_from_entries(entries: &[SessionEntry]) -> bool {
    entries
        .iter()
        .rev()
        .find_map(legacy_marker)
        .unwrap_or(false)
}

/// Explicit engine focus temporarily takes precedence over the underlying chat mode.
pub(crate) fn scope_focus<'a>(
    newest_first: impl Iterator<Item = &'a SessionEntry>,
) -> (Option<WorkId>, Option<&'a str>, bool) {
    let mut focus = None;
    let mut uid = None;
    let mut legacy = None;
    for entry in newest_first {
        if focus.is_none()
            && let Some(work) = focus_work_id(entry)
        {
            focus = Some(work);
            uid = focus_work_uid(entry);
            if legacy.is_none()
                && engine_focus(entry).is_some()
                && (work.is_some() || uid.is_some())
            {
                return (work, uid, false);
            }
        }
        if legacy.is_none() {
            legacy = legacy_marker(entry);
        }
        if focus.is_some() && legacy.is_some() {
            break;
        }
    }
    (focus.flatten(), uid, legacy.unwrap_or(false))
}

/// Inspect focus markers without cloning transcript contents.
pub(crate) fn work_branch_rev(manager: &SessionManager) -> impl Iterator<Item = &SessionEntry> {
    std::iter::successors(manager.get_leaf_entry(), move |entry| {
        manager.get_entry(entry.parent_id()?)
    })
    .take(manager.get_entry_count())
}

fn legacy_marker(entry: &SessionEntry) -> Option<bool> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    // A mode switch commits both focus release and scoped chat in one entry.
    if custom.custom_type == ACTIVE_WORK_CUSTOM_TYPE
        && custom
            .data
            .as_ref()
            .and_then(|data| data.get("isolatedChat"))
            .and_then(JsonValue::as_bool)
            == Some(true)
    {
        return Some(false);
    }
    (custom.custom_type == LEGACY_SCOPE_CUSTOM_TYPE).then(|| {
        custom
            .data
            .as_ref()
            .and_then(|data| data.get("enabled"))
            .and_then(JsonValue::as_bool)
            .unwrap_or(false)
    })
}

fn engine_focus(entry: &SessionEntry) -> Option<Option<WorkId>> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.data.as_ref()?.get("engineFocus")?.as_bool()? {
        return focus_work_id(entry);
    }
    None
}

fn engine_unfocused(entries: &[SessionEntry]) -> bool {
    entries
        .iter()
        .rev()
        .find(|entry| focus_work_id(entry).is_some())
        .is_some_and(|entry| engine_focus(entry) == Some(None) && focus_work_uid(entry).is_none())
}

/// Work-scoped 压缩 checkpoint 的持久化载荷。
///
/// `covered_entry_ids` 是“已被摘要替代”的条目 id（基线 + 该 Work 片段）；replay
/// 按 id 跳过这些条目，原始 JSONL 不删改。其它 Work 的条目永远不该出现在这里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkContextCheckpoint {
    /// Work 全局 uid（旧账本可能缺失）。
    pub work_uid: Option<String>,
    /// 会话内数字 Work id（十进制字符串，避免 JS 数字舍入）。
    pub work_id: String,
    /// 压缩摘要。
    pub summary: String,
    /// 已被该摘要覆盖的条目 id。
    pub covered_entry_ids: Vec<String>,
    /// 创建时间（Unix 毫秒）。
    pub created_at_ms: u64,
    /// 生成该 checkpoint 的策略版本。
    pub policy_version: u32,
}

/// 构造 `append_custom_entry` 的 data（键名与规范一致）。
pub fn checkpoint_data(checkpoint: &WorkContextCheckpoint) -> JsonValue {
    serde_json::json!({
        "workUid": checkpoint.work_uid,
        "workId": checkpoint.work_id,
        "summary": checkpoint.summary,
        "coveredEntryIds": checkpoint.covered_entry_ids,
        "createdAtMs": checkpoint.created_at_ms,
        "policyVersion": checkpoint.policy_version,
    })
}

/// 解析一条 custom entry；不是 checkpoint 或不可解析时返回 `None`。
pub fn work_checkpoint(entry: &SessionEntry) -> Option<WorkContextCheckpoint> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.custom_type != WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE {
        return None;
    }
    let data = custom.data.as_ref()?;
    let summary = data.get("summary")?.as_str()?.to_string();
    let work_id = match data.get("workId")? {
        JsonValue::String(text) => text.clone(),
        JsonValue::Number(number) => number.as_i64()?.to_string(),
        _ => return None,
    };
    let covered_entry_ids = data
        .get("coveredEntryIds")
        .and_then(JsonValue::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(WorkContextCheckpoint {
        work_uid: data
            .get("workUid")
            .and_then(JsonValue::as_str)
            .map(ToString::to_string),
        work_id,
        summary,
        covered_entry_ids,
        created_at_ms: data
            .get("createdAtMs")
            .and_then(JsonValue::as_u64)
            .unwrap_or(0),
        policy_version: u32::try_from(
            data.get("policyVersion")
                .and_then(JsonValue::as_u64)
                .unwrap_or(1),
        )
        .ok()?,
    })
}

pub use kiana_session_core::recovery::WorkContextCheckpointV3;
use kiana_session_core::recovery::{
    RECOVERY_REPLAY_SCHEMA_VERSION, TranscriptEntryFact, UnboundCheckpointHint,
    WORK_CHECKPOINT_POLICY_VERSION, WorkContextCheckpointV2, covered_entries_digest,
};

pub(crate) fn transcript_entry_fact(entry: &SessionEntry) -> TranscriptEntryFact {
    let bytes = kiana_session_core::session_manager::entry_json_string(entry);
    TranscriptEntryFact::from_bytes(entry.id().to_string(), bytes.as_bytes())
}

/// Bind coverage in branch order, independent of the order supplied by the compactor.
pub fn bind_work_checkpoint(
    checkpoint: &WorkContextCheckpoint,
    run_id: Option<&str>,
    history: &[SessionEntry],
) -> Option<WorkContextCheckpointV3> {
    let work_uid = checkpoint.work_uid.as_ref()?.clone();
    let requested: std::collections::HashSet<_> = checkpoint.covered_entry_ids.iter().collect();
    let covered: Vec<_> = history
        .iter()
        .filter(|entry| requested.contains(&entry.id().to_string()))
        .map(transcript_entry_fact)
        .collect();
    if covered.len() != requested.len() {
        return None;
    }
    let base_entry_id = covered.first()?.entry_id.clone();
    Some(WorkContextCheckpointV3 {
        work_uid,
        work_id: checkpoint.work_id.clone(),
        // A focused foreground turn can compact an Open Work before any delegated Run exists.
        run_id: run_id
            .map(str::to_owned)
            .unwrap_or_else(|| format!("foreground:{base_entry_id}")),
        base_entry_id,
        covered_entry_ids: covered.iter().map(|entry| entry.entry_id.clone()).collect(),
        covered_digest: covered_entries_digest(&covered),
        summary: checkpoint.summary.clone(),
        created_at_ms: checkpoint.created_at_ms,
        policy_version: WORK_CHECKPOINT_POLICY_VERSION,
        replay_schema_version: RECOVERY_REPLAY_SCHEMA_VERSION,
    })
}

pub fn checkpoint_v3_data(checkpoint: &WorkContextCheckpointV3) -> JsonValue {
    serde_json::json!({
        "workUid": checkpoint.work_uid,
        "workId": checkpoint.work_id,
        "runId": checkpoint.run_id,
        "baseEntryId": checkpoint.base_entry_id,
        "coveredEntryIds": checkpoint.covered_entry_ids,
        "coveredDigest": checkpoint.covered_digest,
        "summary": checkpoint.summary,
        "createdAtMs": checkpoint.created_at_ms,
        "policyVersion": checkpoint.policy_version,
        "replaySchemaVersion": checkpoint.replay_schema_version,
    })
}

pub fn work_checkpoint_v3(entry: &SessionEntry) -> Option<WorkContextCheckpointV3> {
    let legacy = work_checkpoint(entry)?;
    if legacy.policy_version != WORK_CHECKPOINT_POLICY_VERSION {
        return None;
    }
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    let data = custom.data.as_ref()?;
    let base_entry_id = data.get("baseEntryId")?.as_str()?.to_owned();
    let run_id = data.get("runId")?.as_str()?.to_owned();
    if run_id.is_empty() {
        return None;
    }
    Some(WorkContextCheckpointV3 {
        work_uid: legacy.work_uid?,
        work_id: legacy.work_id,
        run_id,
        base_entry_id,
        covered_entry_ids: data
            .get("coveredEntryIds")?
            .as_array()?
            .iter()
            .map(|id| id.as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
        covered_digest: data.get("coveredDigest")?.as_str()?.to_owned(),
        summary: legacy.summary,
        created_at_ms: legacy.created_at_ms,
        policy_version: legacy.policy_version,
        replay_schema_version: u32::try_from(data.get("replaySchemaVersion")?.as_u64()?).ok()?,
    })
}

pub fn unbound_work_checkpoint_hint(
    history: &[SessionEntry],
    active: WorkId,
    work_uid: Option<&str>,
) -> Option<UnboundCheckpointHint> {
    let id = active.0.to_string();
    history.iter().enumerate().rev().find_map(|(at, entry)| {
        let checkpoint = work_checkpoint(entry)?;
        if checkpoint.policy_version > 2
            || checkpoint.work_id != id
            || checkpoint
                .work_uid
                .as_deref()
                .is_some_and(|uid| Some(uid) != work_uid)
            || checkpoint.covered_entry_ids.is_empty()
        {
            return None;
        }
        let entries: std::collections::HashSet<_> =
            history[..at].iter().map(SessionEntry::id).collect();
        if !checkpoint
            .covered_entry_ids
            .iter()
            .all(|id| entries.contains(id.as_str()))
        {
            return None;
        }
        Some(UnboundCheckpointHint {
            checkpoint: WorkContextCheckpointV2 {
                covered_entry_ids: checkpoint.covered_entry_ids,
                summary: checkpoint.summary,
            },
            unbound: true,
        })
    })
}

/// Return a verified v3 baseline. Legacy summaries are exposed separately as hints.
pub fn latest_work_checkpoint(
    history: &[SessionEntry],
    active: WorkId,
    work_uid: Option<&str>,
) -> Option<(String, WorkContextCheckpoint)> {
    let work_uid = work_uid?;
    let work_id = active.0.to_string();
    for (at, entry) in history.iter().enumerate().rev() {
        let SessionEntry::Custom(custom) = entry else {
            continue;
        };
        if custom.custom_type != WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE {
            continue;
        }
        let Some(data) = custom.data.as_ref() else {
            continue;
        };
        let version = data.get("policyVersion").and_then(JsonValue::as_u64);
        let uid_matches = data.get("workUid").and_then(JsonValue::as_str) == Some(work_uid);
        let id_matches = active != UNFOCUSED_CHECKPOINT_ID
            && data.get("workId").and_then(JsonValue::as_str) == Some(work_id.as_str());
        if version.is_some_and(|version| version <= 2) || !(uid_matches || id_matches) {
            continue;
        }
        let metadata = work_checkpoint(entry)?;
        let checkpoint = work_checkpoint_v3(entry)?;
        let facts: Vec<_> = history[..at].iter().map(transcript_entry_fact).collect();
        return checkpoint
            .validates(work_uid, &work_id, &facts)
            .then(|| (entry.id().to_string(), metadata));
    }
    None
}

/// checkpoint 对应的基线消息（compactionSummary 角色，不提升为 system）。
pub fn checkpoint_message(checkpoint: &WorkContextCheckpoint) -> AgentMessage {
    let timestamp = kiana_ai::model_catalog::js_date_to_iso_string(checkpoint.created_at_ms as i64);
    kiana_session_core::messages::create_compaction_summary_message(
        &checkpoint.summary,
        0.0,
        &timestamp,
    )
    .to_agent_message()
}

/// 会话是否出现过 Work 焦点历史（包括已清除/损坏的标记）。
pub fn has_focus_history(entries: &[SessionEntry]) -> bool {
    entries.iter().any(|entry| focus_work_id(entry).is_some())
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
    /// Whether the request was scoped to a focused Work.
    pub focus_applied: bool,
    /// 当前选中的 Work。
    pub work_id: Option<WorkId>,
    /// 作用域判定结果。
    pub status: ScopeStatus,
    /// 解析后的规范 Work uid（Applied 时）。
    pub work_uid: Option<String>,
    /// Degraded 的原因（已脱敏/有界）。
    pub degraded_reason: Option<String>,
    /// 分支历史里是否出现过 focus 标记（用于区分“从未 Work”与“标记被裁剪”）。
    pub marker_found: bool,
}

impl ScopedProjection {
    pub(crate) fn checkpoint_identity(
        &self,
        conversation_id: &str,
    ) -> (Option<WorkId>, Option<String>) {
        if self.status == ScopeStatus::PersonalHome {
            (
                Some(UNFOCUSED_CHECKPOINT_ID),
                Some(home_checkpoint_uid(conversation_id)),
            )
        } else if self.status == ScopeStatus::Unfocused {
            (
                Some(UNFOCUSED_CHECKPOINT_ID),
                Some(unfocused_checkpoint_uid(conversation_id)),
            )
        } else if self.status == ScopeStatus::Applied && self.work_uid.is_some() {
            // UID-only Works use the reserved numeric checkpoint slot. The UID
            // remains part of checkpoint validation and distinguishes them.
            (
                self.work_id.or(Some(UNFOCUSED_CHECKPOINT_ID)),
                self.work_uid.clone(),
            )
        } else {
            (self.work_id, self.work_uid.clone())
        }
    }

    pub(crate) fn latest_checkpoint(
        &self,
        history: &[SessionEntry],
        conversation_id: &str,
    ) -> Option<(String, WorkContextCheckpoint)> {
        let (work_id, work_uid) = self.checkpoint_identity(conversation_id);
        latest_work_checkpoint(history, work_id?, work_uid.as_deref())
    }
}

/// 请求目的（attestation 作用域）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestPurpose {
    /// 主 assistant 请求（经过 prepare/transform）。
    MainTurn,
    /// 子代理 / reviewer 的一次 LLM 分发。
    SubagentTurn,
    /// 压缩摘要。
    Compaction,
    /// 分支摘要。
    BranchSummary,
    /// bug report 摘要。
    BugReport,
}

/// 编译器为一次即将分发的请求签发的 attestation。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestAttestation {
    /// 请求目的。
    pub purpose: RequestPurpose,
    /// wire digest（LLM 消息 + 回放工具名）。
    pub digest: String,
    /// 签发时间（毫秒）。
    pub created_at_ms: u64,
}

/// 一次请求的作用域判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeStatus {
    /// 从未启用 Work，或用户显式开启 LegacyChat。
    LegacyChat,
    /// The user cleared Work focus. Only ordinary chat remains in the request.
    Unfocused,
    /// The personal PM conversation outside a specific Work.
    PersonalHome,
    /// 按 active Work 正常过滤。
    Applied,
    /// 标记/账本不可用，调用方显式允许后才退回完整投影。
    Degraded,
}

impl ScopeStatus {
    pub(crate) fn is_filtered(self) -> bool {
        matches!(self, Self::Applied | Self::Unfocused | Self::PersonalHome)
    }
}

// Positive numeric IDs belong to ledger Works. Use an independent identity for normal chat.
const UNFOCUSED_CHECKPOINT_ID: WorkId = WorkId(0);

fn unfocused_checkpoint_uid(conversation_id: &str) -> String {
    format!("chat:{conversation_id}")
}

/// typed 上下文作用域/attestation 失败。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ContextScopeError {
    /// 会话已有 Work 但没有焦点。
    #[error(
        "WorkFocusRequired: this conversation has Work history but no active focus; run `/work use <id>` or `/work legacy on`. works: {work_ids:?}"
    )]
    WorkFocusRequired {
        /// 账本里的 Work id（用于错误文案；已排序）。
        work_ids: Vec<String>,
    },
    /// 标记/账本不可用且调用方未允许降级。
    #[error("ContextScopeUnavailable: {reason}")]
    ContextScopeUnavailable {
        /// 原因。
        reason: String,
    },
    /// 请求没有经过本会话编译器的 attestation。
    #[error(
        "ContextAttestationMissing: the request was not compiled by the session context compiler"
    )]
    ContextAttestationMissing,
    /// 即将发送的 context 与编译器产出的摘要不一致。
    #[error("ContextAttestationMismatch: expected {expected}, got {actual}")]
    ContextAttestationMismatch {
        /// 编译器摘要前缀（16 hex）。
        expected: String,
        /// 实际摘要前缀。
        actual: String,
    },
}

impl ContextScopeError {
    /// 稳定错误名（事件/诊断/测试使用）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::WorkFocusRequired { .. } => "WorkFocusRequired",
            Self::ContextScopeUnavailable { .. } => "ContextScopeUnavailable",
            Self::ContextAttestationMissing => "ContextAttestationMissing",
            Self::ContextAttestationMismatch { .. } => "ContextAttestationMismatch",
        }
    }

    /// 转成流函数入口使用的 `AiError`（非可重试）。
    pub fn to_ai_error(&self) -> kiana_ai::AiError {
        kiana_ai::AiError::new(kiana_ai::AiErrorKind::Other, self.to_string())
    }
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
        status: ScopeStatus::LegacyChat,
        work_uid: None,
        degraded_reason: None,
        marker_found: false,
    }
}

/// 按 focus 标记过滤投影。
///
/// 保留规则（确定性、无模型参与）：
/// 1. 第一条 focus 标记之前的消息是公共基线，始终保留；
/// 2. 当前 Work 片段保留，其它 Work 片段只从请求副本移除；
/// 3. system 消息始终保留；匹配当前 Work 的最新 checkpoint 摘要作为基线注入，
///    其 `coveredEntryIds` 从请求副本跳过（原始 JSONL 不变）；
/// 4. 投影里没有任何 focus 标记（也没有 checkpoint）时退化为完整投影。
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
        let entry_id = projected.source_entry.id().to_string();
        if !saw_marker || focus == Some(active) {
            messages.extend(projected.messages.iter().cloned());
            included_entry_ids.push(entry_id);
        } else {
            excluded_entries = excluded_entries.saturating_add(1);
        }
    }
    if !saw_marker {
        // 标记被压缩裁剪或来自旧会话：完整投影最安全；revision 记录退化事实。
        let mut unscoped = unscoped_projection(projection);
        unscoped.work_id = Some(active);
        unscoped.marker_found = false;
        return unscoped;
    }
    ScopedProjection {
        messages,
        included_entry_ids,
        excluded_entries,
        focus_applied: true,
        work_id: Some(active),
        status: ScopeStatus::Applied,
        work_uid: None,
        degraded_reason: None,
        marker_found: true,
    }
}

/// 账本 header 的作用域视图（由会话从 `WorkHeader` 投影，避免 work_context 依赖
/// durable 存储层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkScopeHeader {
    /// 会话内数字身份。
    pub work_id: WorkId,
    /// 全局稳定 uid。
    pub work_uid: String,
    /// 唯一可写权威会话。
    pub owner_conversation_id: String,
    /// 引用无法解析。
    pub detached: bool,
    /// 创建来源（user/delegate/migration/fork）。
    pub created_by: String,
}

/// `resolve_scope` 的输入。
#[derive(Debug, Clone)]
pub struct WorkScopeInput<'a> {
    /// 当前焦点。
    pub active_work: Option<WorkId>,
    /// 用户显式开启 LegacyChat。
    pub legacy_enabled: bool,
    /// 调用方显式允许降级。
    pub allow_degraded: bool,
    /// 本会话是否有 durable Work 账本。
    pub ledger_present: bool,
    /// 账本读取错误（有值即 Degraded）。
    pub ledger_error: Option<String>,
    /// 账本 header（只含本会话可见的 Work）。
    pub headers: &'a [WorkScopeHeader],
    /// 当前会话 id（校验 owner）。
    pub conversation_id: &'a str,
    /// 分支里是否出现过 focus 历史。
    pub focus_history: bool,
    /// 会话是否已经启用 Work（焦点历史或用户创建的 Work）。
    pub work_enabled: bool,
}

/// 一次分发的 canonical 摘要：LLM 消息 + 工具名（kiana-json 规则）。
pub fn dispatch_digest(messages: &[kiana_ai::types::Message], tool_names: &[String]) -> String {
    let payload = serde_json::json!({
        "messages": messages,
        "tools": tool_names,
    });
    let text = kiana_json::stringify(&kiana_json::normalize_numbers(payload));
    crate::subagent::result::sha256_hex(text.as_bytes())
}

/// 实际分发摘要：工具名从消息里的 `toolsAdded`/`toolsRemoved` 回放，保证与 provider
/// 看到的声明一致。
pub fn wire_digest(messages: &[kiana_ai::types::Message]) -> String {
    let tools: Vec<String> = kiana_ai::utils::transcript::get_current_tools(messages)
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    dispatch_digest(messages, &tools)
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
    /// 作用域判定结果。
    pub status: ScopeStatus,
    /// 规范 Work uid（Applied 时）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_uid: Option<String>,
    /// Degraded 的原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded_reason: Option<String>,
    /// 估算 token。
    pub token_estimate: u64,
    /// 实际分发内容的 wire digest（LLM 消息 + 回放工具名；不保存正文）。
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
    final_request_digest: String,
    token_estimate: u64,
    created_at_ms: u64,
) -> ContextRevision {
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
        status: scoped.status,
        work_uid: scoped.work_uid.clone(),
        degraded_reason: scoped.degraded_reason.clone(),
        token_estimate,
        final_request_digest,
        created_at_ms,
    }
}

impl ContextRevision {
    /// 用最终 wire digest 覆盖摘要并重算 revision id（transform 之后调用）。
    pub fn set_final_digest(&mut self, digest: String) {
        self.revision_id = crate::subagent::result::sha256_hex(
            format!(
                "{}:{}:{}:{}",
                self.conversation_id, digest, self.created_at_ms, self.policy_version
            )
            .as_bytes(),
        );
        self.final_request_digest = digest;
    }
}

/// 构造注入请求副本的 `<work-context source="user_data">` 消息（有界、XML 转义）。
///
/// Work 来自用户/委派输入，是**参考数据**，不能提升为 system 指令。
pub fn work_context_attachment(record: &WorkRecord) -> String {
    work_context_attachment_with_header(record, None)
}

/// 请求级 Work 上下文附件：header（权威业务定义）+ 当前 Run 的执行状态。
///
/// `header` 提供 objective / constraints / acceptance criteria，即使该 Work 还没有
/// 任何 Run 也必须注入（CTX-01）；`record` 提供当前 Run 的终态与证据摘要。两者都
/// 以 `source="user_data"` 的普通 user 消息进入请求，**不是** system 指令。
pub fn work_context_attachment_with_header(
    record: &WorkRecord,
    header: Option<&WorkHeader>,
) -> String {
    let status = match &record.state {
        WorkState::Running { .. } => "running",
        WorkState::Terminal { result, .. } => result.terminal.status(),
    };
    let mut text =
        work_header_attachment_inner(header, record.work_id, status, &record.request.profile);
    append_run_state(&mut text, record);
    text.push_str("</work-context>");
    text
}

/// 零 Run Work 的请求级附件。
///
/// 用户创建 Work 并 `set_active_work` 后，可能还没有任何 Run；此时账本里只有
/// `WorkHeader`。CTX-01 要求下一次 provider 请求仍然携带 objective、constraints
/// 与 acceptance criteria，否则模型的推理视图与 Work 的权威定义脱节。
pub fn work_header_attachment(header: &WorkHeader) -> String {
    let mut text = work_header_attachment_inner(
        Some(header),
        header.work_id,
        header.state.as_str(),
        &header.default_profile,
    );
    text.push_str("</work-context>");
    text
}

/// 仅具有稳定 UID 的 Work 没有归档 header，也必须传递已确认的目标与限制。
pub(crate) fn current_work_attachment(current: &crate::work_d0::ledger::WorkLedgerV3) -> String {
    let mut text = format!(
        "<work-context status=\"{}\" source=\"user_data\">\nworkUid: {}\n",
        current.lifecycle.as_str(),
        escape_xml(current.work_uid.as_str())
    );
    if let Some(objective) = &current.control.objective {
        text.push_str(&format!(
            "objective: {}\n",
            escape_xml(&bound(objective, 2000))
        ));
    }
    append_must_not(&mut text, &current.control);
    text.push_str("</work-context>");
    text
}

/// 保留已确认的禁止事项原文，避免普通摘要截断否定语义。
fn append_must_not(text: &mut String, control: &crate::work_d0::control::WorkControl) {
    if let Some(goal) = &control.goal_contract
        && !goal.must_not().is_empty()
    {
        text.push_str(&format!(
            "must_not (confirmed intent revision {}):\n",
            goal.revision().0
        ));
        for clause in goal.must_not().values() {
            text.push_str(&format!("- {}\n", escape_xml(clause.text())));
        }
    }
}

fn work_header_attachment_inner(
    header: Option<&WorkHeader>,
    work_id: WorkId,
    status: &str,
    profile: &str,
) -> String {
    let mut text = format!(
        "<work-context workId=\"{}\" status=\"{}\" profile=\"{}\" source=\"user_data\">\n",
        work_id.0,
        escape_xml(status),
        escape_xml(profile)
    );
    if let Some(header) = header {
        text.push_str(&format!("workUid: {}\n", escape_xml(&header.work_uid)));
        text.push_str(&format!(
            "objective: {}\n",
            escape_xml(&bound(&header.objective, 2000))
        ));
        append_must_not(&mut text, &header.control);
        if !header.constraints.is_empty() {
            text.push_str("constraints:\n");
            for constraint in header.constraints.iter().take(20) {
                text.push_str(&format!("- {}\n", escape_xml(&bound(constraint, 500))));
            }
        }
        if !header.acceptance_criteria.is_empty() {
            text.push_str("acceptance:\n");
            for criterion in header.acceptance_criteria.iter().take(20) {
                text.push_str(&format!("- {}\n", escape_xml(&bound(criterion, 500))));
            }
        }
        if let Some(source) = &header.forked_from {
            text.push_str(&format!("forkedFrom: {}\n", escape_xml(source)));
        }
    }
    text
}

/// 在 `work_header_attachment_inner` 之后追加当前 Run 的终态与证据摘要。
/// 调用方只在有 `WorkRecord` 时使用；header 存在时同时包含业务定义。
fn append_run_state(text: &mut String, record: &WorkRecord) {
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
}

fn bound(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut bounded: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    bounded.push_str("...");
    bounded
}

pub(crate) fn escape_xml(text: &str) -> String {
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
mod tests;
