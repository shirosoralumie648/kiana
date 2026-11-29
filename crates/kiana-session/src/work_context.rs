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
//! 压缩：活动 Work 下写 `kiana.work.context_checkpoint` custom entry（I11），
//! 只覆盖该 Work 的请求视图；LegacyChat 仍写全局 compaction。

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::JsonValue;
use kiana_session_core::session_manager::{SessionEntry, SessionProjection};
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
pub const WORK_CONTEXT_POLICY_VERSION: u32 = 3;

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

/// `/work legacy on|off` 的 custom entry data。
pub fn legacy_marker_data(enabled: bool) -> JsonValue {
    serde_json::json!({"enabled": enabled})
}

/// 从分支读取最后一次显式 LegacyChat 开关。
pub fn legacy_mode_from_entries(entries: &[SessionEntry]) -> bool {
    for entry in entries.iter().rev() {
        let SessionEntry::Custom(custom) = entry else {
            continue;
        };
        if custom.custom_type != LEGACY_SCOPE_CUSTOM_TYPE {
            continue;
        }
        return custom
            .data
            .as_ref()
            .and_then(|data| data.get("enabled"))
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
    }
    false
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
        if version.is_some_and(|version| version <= 2)
            || (data.get("workUid").and_then(JsonValue::as_str) != Some(work_uid)
                && data.get("workId").and_then(JsonValue::as_str) != Some(work_id.as_str()))
        {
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
    /// 是否真的按 focus 标记过滤（false = 完整投影/退化）。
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
    /// 按 active Work 正常过滤。
    Applied,
    /// 标记/账本不可用，调用方显式允许后才退回完整投影。
    Degraded,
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
        let always_keep = projected
            .messages
            .iter()
            .all(|message| message.role() == "system");
        if always_keep || focus.is_none() || focus == Some(active) {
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

/// 解析一次请求的作用域（唯一判定入口；`scope_projection` 只负责过滤）。
///
/// - `Applied`：有焦点，且（有账本时）header 存在、owner 匹配、未 detached；
/// - `LegacyChat`：从未出现过 Work/焦点，或用户显式 `legacy on`；
/// - `Degraded`：标记被裁剪/账本不可读/owner 不匹配；只有 `allow_degraded` 才退回
///   完整投影（`focus_applied=false` + `degraded_reason`），否则 typed error；
/// - `WorkFocusRequired`：账本里有用户创建的 Work 但当前无焦点。
pub fn resolve_scope(
    projection: &SessionProjection,
    history: &[SessionEntry],
    input: &WorkScopeInput<'_>,
) -> Result<ScopedProjection, ContextScopeError> {
    let degraded = |reason: String| -> Result<ScopedProjection, ContextScopeError> {
        if !input.allow_degraded {
            return Err(ContextScopeError::ContextScopeUnavailable { reason });
        }
        let mut unscoped = unscoped_projection(projection);
        unscoped.work_id = input.active_work;
        unscoped.status = ScopeStatus::Degraded;
        unscoped.degraded_reason = Some(reason);
        unscoped.marker_found = input.focus_history;
        Ok(unscoped)
    };

    if input.legacy_enabled {
        let mut unscoped = unscoped_projection(projection);
        unscoped.marker_found = input.focus_history;
        return Ok(unscoped);
    }
    if let Some(error) = &input.ledger_error {
        return degraded(format!("work ledger is unreadable: {error}"));
    }
    let header = |work_id: WorkId| {
        input
            .headers
            .iter()
            .find(|header| header.work_id == work_id)
            .cloned()
    };
    match input.active_work {
        Some(active) => {
            if !input.focus_history {
                return degraded(format!(
                    "focus marker for work {} is missing from the branch history",
                    active.0
                ));
            }
            // 先校验账本 header，再投影：checkpoint 归属需要权威 uid。
            let resolved_header = if input.ledger_present {
                let Some(header) = header(active) else {
                    return degraded(format!(
                        "work {} is not present in this conversation's ledger",
                        active.0
                    ));
                };
                if header.detached {
                    return degraded(format!("work {} is detached", active.0));
                }
                if header.owner_conversation_id != input.conversation_id {
                    return degraded(format!(
                        "work {} is owned by another conversation",
                        active.0
                    ));
                }
                Some(header)
            } else {
                None
            };
            let work_uid = resolved_header
                .map(|header| header.work_uid)
                .unwrap_or_else(|| {
                    // Focus-only sessions have no ledger UID. Bind their checkpoints to
                    // the conversation as well as the numeric focus to avoid cross-session reuse.
                    format!("focus:{}:{}", input.conversation_id, active.0)
                });
            let mut scoped =
                scope_projection_with_history_for(projection, history, active, Some(&work_uid));
            if !scoped.marker_found {
                return degraded(format!(
                    "focus marker for work {} is missing from the branch history",
                    active.0
                ));
            }
            scoped.work_uid = Some(work_uid);
            scoped.status = ScopeStatus::Applied;
            Ok(scoped)
        }
        None => {
            let has_user_work = input
                .headers
                .iter()
                .any(|header| header.created_by != "delegate" && !header.detached);
            if input.work_enabled || has_user_work {
                let mut work_ids: Vec<String> = input
                    .headers
                    .iter()
                    .filter(|header| header.created_by != "delegate")
                    .map(|header| header.work_id.0.to_string())
                    .collect();
                work_ids.sort();
                work_ids.dedup();
                return Err(ContextScopeError::WorkFocusRequired { work_ids });
            }
            let mut unscoped = unscoped_projection(projection);
            unscoped.marker_found = input.focus_history;
            Ok(unscoped)
        }
    }
}

/// 按 `branch` 历史给投影条目归属，过滤掉其它 Work 的片段。
///
/// 与 [`scope_projection`] 的区别：即使 focus 标记被压缩裁剪出**投影**，只要它还在
/// 分支历史里，就能按条目 id 恢复归属，不会退回全量。
pub fn scope_projection_with_history(
    projection: &SessionProjection,
    history: &[SessionEntry],
    active: WorkId,
) -> ScopedProjection {
    scope_projection_with_history_for(projection, history, active, None)
}

/// [`scope_projection_with_history`] 的完整形态：带 Work uid 时只应用匹配的 checkpoint。
pub fn scope_projection_with_history_for(
    projection: &SessionProjection,
    history: &[SessionEntry],
    active: WorkId,
    work_uid: Option<&str>,
) -> ScopedProjection {
    let mut owners: std::collections::HashMap<String, Option<WorkId>> =
        std::collections::HashMap::new();
    let mut current: Option<WorkId> = None;
    let mut marker_found = false;
    for entry in history {
        if let Some(marker) = focus_work_id(entry) {
            marker_found = true;
            current = marker;
            continue;
        }
        owners.insert(entry.id().to_string(), current);
    }
    let checkpoint = latest_work_checkpoint(history, active, work_uid);
    let covered: std::collections::HashSet<&str> = checkpoint
        .as_ref()
        .map(|(_, checkpoint)| {
            checkpoint
                .covered_entry_ids
                .iter()
                .map(String::as_str)
                .collect()
        })
        .unwrap_or_default();
    let mut messages = Vec::new();
    let mut included_entry_ids = Vec::new();
    let mut excluded_entries = 0usize;
    if let Some((checkpoint_id, checkpoint_value)) = &checkpoint {
        messages.push(checkpoint_message(checkpoint_value));
        included_entry_ids.push(checkpoint_id.clone());
    }
    for projected in &projection.entries {
        if focus_work_id(&projected.source_entry).is_some() {
            marker_found = true;
            continue;
        }
        if projected.messages.is_empty() {
            continue;
        }
        let entry_id = projected.source_entry.id().to_string();
        if covered.contains(entry_id.as_str()) {
            excluded_entries = excluded_entries.saturating_add(1);
            continue;
        }
        // checkpoint 已吸收旧压缩摘要，避免与基线重复。
        if checkpoint.is_some() && matches!(&projected.source_entry, SessionEntry::Compaction(_)) {
            excluded_entries = excluded_entries.saturating_add(1);
            continue;
        }
        let always_keep = projected
            .messages
            .iter()
            .all(|message| message.role() == "system");
        let owner = owners.get(&entry_id).copied().flatten();
        if always_keep || owner.is_none() || owner == Some(active) {
            messages.extend(projected.messages.iter().cloned());
            included_entry_ids.push(entry_id);
        } else {
            excluded_entries = excluded_entries.saturating_add(1);
        }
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
        marker_found,
    }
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

    fn user_message(text: &str, timestamp: i64) -> AgentMessage {
        use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
        AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.to_string()),
            timestamp,
        }))
    }

    fn manager_with(entries: &[(Option<WorkId>, &str)]) -> (SessionManager, SessionProjection) {
        let mut manager =
            SessionManager::create("/tmp", None, None).expect("create in-memory session");
        for (index, (focus, text)) in entries.iter().enumerate() {
            if let Some(focus) = focus {
                manager
                    .append_custom_entry(
                        ACTIVE_WORK_CUSTOM_TYPE,
                        Some(focus_marker_data(Some(*focus))),
                    )
                    .expect("focus");
            }
            manager
                .append_message(user_message(text, index as i64 + 1))
                .expect("message");
        }
        let projection = manager.build_session_projection();
        (manager, projection)
    }

    fn header(work_id: i64, owner: &str, created_by: &str) -> WorkScopeHeader {
        WorkScopeHeader {
            work_id: WorkId(work_id),
            work_uid: format!("uid-{work_id}"),
            owner_conversation_id: owner.to_string(),
            detached: false,
            created_by: created_by.to_string(),
        }
    }

    #[test]
    fn resolve_scope_applies_focus_and_excludes_other_work() {
        let (manager, projection) = manager_with(&[
            (None, "baseline"),
            (Some(WorkId(1)), "alpha"),
            (Some(WorkId(2)), "bravo"),
            (Some(WorkId(1)), "alpha again"),
        ]);
        let headers = vec![header(1, "session", "user"), header(2, "session", "user")];
        let input = WorkScopeInput {
            active_work: Some(WorkId(1)),
            legacy_enabled: false,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &headers,
            conversation_id: "session",
            focus_history: true,
            work_enabled: true,
        };
        let scoped = resolve_scope(&projection, &manager.get_entries(), &input).expect("scope");
        let text = serde_json::to_string(&scoped.messages).expect("json");
        assert!(text.contains("baseline"));
        assert!(text.contains("alpha"));
        assert!(text.contains("alpha again"));
        assert!(!text.contains("bravo"));
        assert_eq!(scoped.status, ScopeStatus::Applied);
        assert_eq!(scoped.work_uid.as_deref(), Some("uid-1"));
        assert!(scoped.focus_applied);
    }

    #[test]
    fn resolve_scope_survives_a_marker_that_is_pruned_from_the_projection() {
        let (manager, mut projection) = manager_with(&[
            (None, "baseline"),
            (Some(WorkId(1)), "alpha"),
            (Some(WorkId(2)), "bravo"),
        ]);
        // 模拟压缩：标记条目不在投影里，但仍在分支历史中。
        projection
            .entries
            .retain(|entry| focus_work_id(&entry.source_entry).is_none());
        let headers = vec![header(1, "session", "user"), header(2, "session", "user")];
        let input = WorkScopeInput {
            active_work: Some(WorkId(1)),
            legacy_enabled: false,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &headers,
            conversation_id: "session",
            focus_history: true,
            work_enabled: true,
        };
        let scoped = resolve_scope(&projection, &manager.get_entries(), &input)
            .expect("history keeps the ownership");
        let text = serde_json::to_string(&scoped.messages).expect("json");
        assert!(text.contains("alpha"));
        assert!(!text.contains("bravo"));
        assert_eq!(scoped.status, ScopeStatus::Applied);
    }

    #[test]
    fn work_focus_required_when_a_user_work_exists_without_focus() {
        let (manager, projection) = manager_with(&[(None, "chat")]);
        let headers = vec![header(5, "session", "user")];
        let input = WorkScopeInput {
            active_work: None,
            legacy_enabled: false,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &headers,
            conversation_id: "session",
            focus_history: false,
            work_enabled: true,
        };
        let error = resolve_scope(&projection, &manager.get_entries(), &input)
            .expect_err("WorkFocusRequired");
        assert_eq!(error.name(), "WorkFocusRequired");
        assert!(error.to_string().contains("[\"5\"]"), "{error}");
    }

    #[test]
    fn delegate_created_works_do_not_require_focus() {
        let (manager, projection) = manager_with(&[(None, "chat")]);
        let headers = vec![header(5, "session", "delegate")];
        let input = WorkScopeInput {
            active_work: None,
            legacy_enabled: false,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &headers,
            conversation_id: "session",
            focus_history: false,
            work_enabled: false,
        };
        let scoped = resolve_scope(&projection, &manager.get_entries(), &input).expect("legacy");
        assert_eq!(scoped.status, ScopeStatus::LegacyChat);
    }

    #[test]
    fn legacy_opt_in_bypasses_focus_required() {
        let (manager, projection) = manager_with(&[(None, "chat")]);
        let headers = vec![header(5, "session", "user")];
        let input = WorkScopeInput {
            active_work: None,
            legacy_enabled: true,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &headers,
            conversation_id: "session",
            focus_history: false,
            work_enabled: true,
        };
        let scoped = resolve_scope(&projection, &manager.get_entries(), &input).expect("legacy");
        assert_eq!(scoped.status, ScopeStatus::LegacyChat);
        assert!(!scoped.focus_applied);
    }

    #[test]
    fn unavailable_scope_fails_closed_unless_explicitly_degraded() {
        let (manager, projection) = manager_with(&[(Some(WorkId(9)), "chat")]);
        let input = WorkScopeInput {
            active_work: Some(WorkId(9)),
            legacy_enabled: false,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &[],
            conversation_id: "session",
            focus_history: true,
            work_enabled: true,
        };
        let error = resolve_scope(&projection, &manager.get_entries(), &input)
            .expect_err("missing header must fail closed");
        assert_eq!(error.name(), "ContextScopeUnavailable");

        let mut allowed = input.clone();
        allowed.allow_degraded = true;
        let scoped =
            resolve_scope(&projection, &manager.get_entries(), &allowed).expect("degraded");
        assert_eq!(scoped.status, ScopeStatus::Degraded);
        assert!(!scoped.focus_applied);
        assert!(scoped.degraded_reason.is_some());
    }

    #[test]
    fn wire_digest_matches_the_dispatch_shape_and_is_sensitive() {
        use kiana_ai::types::{Message, Tool};
        let user = Message::User(kiana_ai::types::UserMessage {
            role: kiana_ai::types::UserRole::User,
            content: kiana_ai::types::UserContent::Text("hello".to_string()),
            timestamp: 1,
        });
        let system = Message::System(kiana_ai::types::SystemMessage {
            role: kiana_ai::types::SystemRole::System,
            content: kiana_ai::types::SystemContent::Text("sys".to_string()),
            sections: None,
            tools_added: Some(vec![Tool {
                name: "read".to_string(),
                description: String::new(),
                parameters: serde_json::json!({"type": "object"}),
                constrained_sampling: None,
            }]),
            tools_removed: None,
            timestamp: 0,
        });
        let messages = vec![system.clone(), user.clone()];
        let first = wire_digest(&messages);
        assert_eq!(first, wire_digest(&messages));
        assert_ne!(first, wire_digest(&[user]));
        let mut changed = messages.clone();
        changed.push(Message::User(kiana_ai::types::UserMessage {
            role: kiana_ai::types::UserRole::User,
            content: kiana_ai::types::UserContent::Text("world".to_string()),
            timestamp: 2,
        }));
        assert_ne!(first, wire_digest(&changed));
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
