//! 计划状态 v1 的线格式及会话条目折叠。

use kiana_config::settings::PlanMode;
use kiana_policy::PermissionMode;
use kiana_session_core::session_manager::SessionEntry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::SessionPlanState;

pub(super) const PLAN_STATE_ENTRY: &str = "kiana.plan.state";
const LEGACY_PLAN_ENTRY: &str = "plan-mode";
const SCHEMA_VERSION: u64 = 1;
// 会话 JSON 采用 JavaScript 数字格式，revision 必须能够精确往返。
pub(super) const MAX_PLAN_REVISION: u64 = (1 << 53) - 1;

/// 计划跟踪工具与会话条目共用的步骤状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Completed,
    Blocked,
}

impl PlanStepStatus {
    pub(super) const ALL: [Self; 4] = [
        Self::Pending,
        Self::InProgress,
        Self::Completed,
        Self::Blocked,
    ];

    /// 返回持久化与恢复文本使用的状态名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Blocked => "blocked",
        }
    }

    pub(super) const fn markdown_marker(self) -> &'static str {
        match self {
            Self::Completed => "[x]",
            Self::InProgress => "[~]",
            Self::Pending => "[ ]",
            Self::Blocked => "[!]",
        }
    }
}

impl SessionPlanState {
    pub(super) fn is_empty_plan(&self) -> bool {
        self.steps.is_empty()
            && self
                .content
                .as_deref()
                .is_none_or(|content| content.trim().is_empty())
    }

    /// 为新版本分配身份和时间，保留同一份计划的既有标识。
    pub(super) fn advance_revision(&mut self, updated_at: i64) -> Option<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .filter(|revision| *revision <= MAX_PLAN_REVISION)?;
        if self
            .plan_id
            .as_deref()
            .is_none_or(|id| id.trim().is_empty())
        {
            self.plan_id = Some(uuid::Uuid::new_v4().to_string());
        }
        self.updated_at = Some(updated_at);
        Some(())
    }
}

/// 一个计划步骤及 TodoWrite 的可选进行时文案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    pub step: String,
    pub status: PlanStepStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_form: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanStateV1 {
    plan_id: String,
    revision: u64,
    steps: Vec<PlanStep>,
    plan_mode: PlanMode,
    approved: bool,
    path: Option<String>,
    content: Option<String>,
    pre_plan_mode: Option<PermissionMode>,
    updated_at: i64,
    explanation: Option<String>,
}

pub(super) fn entry_data(
    state: &SessionPlanState,
    mode: PlanMode,
) -> Result<Value, kiana_json::ParseError> {
    let data = json!({
        "schemaVersion": SCHEMA_VERSION,
        "planId": state.plan_id,
        "revision": state.revision,
        "steps": state.steps,
        "planMode": mode,
        "approved": state.approved,
        "path": state.path,
        "content": state.content,
        "prePlanMode": state.pre_plan_mode,
        "updatedAt": state.updated_at,
        "explanation": state.explanation,
    });
    // 会话管理器收取 JSON 值并负责写外壳。在交给它前走与落盘一致的键序和数字格式。
    kiana_json::parse(&kiana_json::stringify(&kiana_json::sort_js_keys(&data))).inspect_err(
        |error| {
            kiana_core::tracing::warn!(
                target: "kiana::plan_state",
                "{}: encode failed: {error}",
                PLAN_STATE_ENTRY
            );
        },
    )
}

pub(super) fn fold<'a>(entries: impl IntoIterator<Item = &'a SessionEntry>) -> SessionPlanState {
    let mut state = SessionPlanState::default();
    for entry in entries {
        if let SessionEntry::Custom(custom) = entry {
            observe_entry(&mut state, &custom.custom_type, custom.data.as_ref());
        }
    }
    state
}

pub(super) fn is_plan_entry(custom_type: &str) -> bool {
    matches!(custom_type, PLAN_STATE_ENTRY | LEGACY_PLAN_ENTRY)
}

pub(super) fn observe_entry(state: &mut SessionPlanState, custom_type: &str, data: Option<&Value>) {
    match custom_type {
        PLAN_STATE_ENTRY => match decode_v1(data) {
            Ok(next) if next.revision >= state.revision => *state = next,
            Ok(_) => {}
            Err(reason) => kiana_core::tracing::warn!(
                target: "kiana::plan_state",
                "{}: {reason}",
                PLAN_STATE_ENTRY
            ),
        },
        LEGACY_PLAN_ENTRY if state.revision == 0 => apply_legacy(state, data),
        _ => {}
    }
}

fn decode_v1(data: Option<&Value>) -> Result<SessionPlanState, String> {
    let invalid = || "invalid plan state data".to_string();
    let data = data.filter(|data| data.is_object()).ok_or_else(invalid)?;
    let version = data
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    if version != SCHEMA_VERSION {
        return Err(format!("unsupported schemaVersion {version}"));
    }
    let wire = PlanStateV1::deserialize(data).map_err(|_| invalid())?;
    if wire.plan_id.trim().is_empty()
        || !(1..=MAX_PLAN_REVISION).contains(&wire.revision)
        || wire.steps.iter().any(|step| {
            step.step.trim().is_empty()
                || step
                    .active_form
                    .as_deref()
                    .is_some_and(|form| form.trim().is_empty())
        })
    {
        return Err(invalid());
    }
    Ok(SessionPlanState {
        plan_id: Some(wire.plan_id),
        revision: wire.revision,
        steps: wire.steps,
        plan_mode: wire.plan_mode != PlanMode::Off,
        approved: wire.approved,
        path: wire.path,
        content: wire.content,
        pre_plan_mode: wire.pre_plan_mode,
        updated_at: Some(wire.updated_at),
        explanation: wire.explanation,
    })
}

fn apply_legacy(state: &mut SessionPlanState, data: Option<&Value>) {
    let Some(data) = data.and_then(Value::as_object) else {
        return;
    };
    if let Some(enabled) = data.get("enabled").and_then(Value::as_bool) {
        state.plan_mode = enabled;
    }
    if let Some(approved) = data.get("approved").and_then(Value::as_bool) {
        state.approved = approved;
    }
    if let Some(content) = data.get("content").and_then(Value::as_str) {
        state.content = Some(content.to_string());
    }
    for key in ["planFilePath", "planPath", "plan_path", "path"] {
        if let Some(path) = data.get(key).and_then(Value::as_str)
            && !path.trim().is_empty()
        {
            state.path = Some(path.to_string());
            break;
        }
    }
}
