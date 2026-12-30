//! 交付后的实际使用反馈：关联当次运行与交付版本，区分交付缺陷和需求变更。
//!
//! 反馈只保存在本地 Work 账本目录下，不修改 Work 的验收记录和交付结构。
//! 没有反馈的交付维持“未知”，不能计成满意。

pub(super) mod link;
mod recovery;
mod storage;
mod submission;
pub(super) mod ui;
mod view;

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::subagent::work_store::{WorkHeader, WorkRecord};
use crate::work_d0::WorkUid;

use super::super::{WorkEngine, WorkEngineError};
use super::safe_text;

pub(super) use storage::{
    encode_feedback_file, feedback_path, load_feedback_file, persist_feedback_file,
};
pub(super) use submission::{commit_feedback_plan, prepare_feedback_submission};
pub(super) use view::{
    feedback_overview_value, preview_feedback_target, project_feedback, response_text,
};

const FEEDBACK_VERSION: u32 = 3;
const PREVIOUS_FEEDBACK_VERSION: u32 = 2;
const LEGACY_FEEDBACK_VERSION: u32 = 1;
const MAX_FEEDBACK_BYTES: u64 = 2 * 1024 * 1024;
const MAX_FEEDBACK_RECORDS: usize = 256;
const MAX_TEXT_CHARS: usize = 2048;
const MAX_VERSION_CHARS: usize = 128;
const MAX_RUN_ID_CHARS: usize = 256;
const MAX_REASON_CHARS: usize = 512;
const MAX_CRITERIA: usize = 64;
const MAX_CRITERION_CHARS: usize = 512;

/// 实际使用问题的两类来源，分别记录，不混为一谈。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UsageIssueKind {
    /// 列顺序本来有约定却做错，属于交付缺陷。
    DeliveryDefect,
    /// 用户今天才改了要求，属于需求变更。
    RequirementChange,
}

impl UsageIssueKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::DeliveryDefect => "delivery_defect",
            Self::RequirementChange => "requirement_change",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::DeliveryDefect => "交付缺陷",
            Self::RequirementChange => "需求变更",
        }
    }
}

/// 用户提交反馈时选择的后续处理方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FeedbackHandling {
    /// 只记录，不启动任务。
    RecordOnly,
    /// 记录并请求返工。
    RequestRework,
}

impl FeedbackHandling {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::RecordOnly => "只记录",
            Self::RequestRework => "请求返工",
        }
    }
}

/// 一条反馈的后续处理结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OutcomeStatus {
    /// 只记录，没有请求返工。
    Recorded,
    /// 反馈已落盘，但返工请求尚未确认。
    ReworkPending,
    /// 已请求返工，等待新的交付。
    ReworkRequested,
    /// 修复后的新交付已经出现。
    ReworkCompleted,
}

impl OutcomeStatus {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Recorded => "已记录",
            Self::ReworkPending => "返工请求待确认",
            Self::ReworkRequested => "已请求返工",
            Self::ReworkCompleted => "返工已完成",
        }
    }
}

/// 提交反馈时请求体。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageFeedbackRequest {
    pub(crate) run_id: String,
    #[serde(default)]
    pub(crate) delivery_version: Option<String>,
    pub(crate) kind: UsageIssueKind,
    pub(crate) expected: String,
    pub(crate) actual: String,
    pub(crate) handling: FeedbackHandling,
}

/// 提交反馈时的原验收快照，后续返工不会覆盖它。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OriginalAcceptance {
    pub(crate) lifecycle: String,
    pub(crate) run_terminal: String,
    pub(crate) verdict: Option<String>,
    pub(crate) report_status: Option<String>,
    pub(crate) workspace_revision: Option<String>,
    pub(crate) reasons: Vec<String>,
    pub(crate) decided_at_ms: Option<u64>,
    pub(crate) proof_run_id: Option<String>,
    pub(crate) acceptance_criteria: Vec<String>,
}

/// 一条反馈的后续处理结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FeedbackOutcome {
    pub(crate) status: OutcomeStatus,
    pub(crate) rework_reason: Option<String>,
    pub(crate) rework_requested_at_ms: Option<u64>,
    pub(crate) follow_up_run_id: Option<String>,
    pub(crate) follow_up_delivery_version: Option<String>,
    pub(crate) follow_up_run_seq: Option<u64>,
}

/// 崩溃恢复时必须核对的原始控制提交条件。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PendingRework {
    pub(crate) command_id: String,
    pub(crate) expected_revision: u64,
    pub(crate) owner_epoch: u64,
}

/// 持久化的一条实际使用反馈。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageFeedback {
    pub(crate) id: String,
    pub(crate) work_uid: String,
    pub(crate) run_id: String,
    pub(crate) delivery_version: String,
    pub(crate) kind: UsageIssueKind,
    pub(crate) expected: String,
    pub(crate) actual: String,
    pub(crate) handling: FeedbackHandling,
    pub(crate) dedup_key: String,
    pub(crate) recorded_at_ms: u64,
    pub(crate) old_draft: bool,
    pub(crate) newer_run_id_at_submit: Option<String>,
    pub(crate) newer_delivery_version_at_submit: Option<String>,
    pub(crate) baseline_tip_run_id: Option<String>,
    pub(crate) baseline_tip_run_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) complete_run_baseline: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) rework_owner_epoch: Option<u64>,
    pub(crate) original_acceptance: OriginalAcceptance,
    pub(crate) outcome: FeedbackOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_rework: Option<PendingRework>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) follow_up_evidence: Option<link::FollowupEvidence>,
}

fn feedback_version() -> u32 {
    LEGACY_FEEDBACK_VERSION
}

/// 本地反馈文件，按会话和 Work 隔离。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageFeedbackFile {
    #[serde(default = "feedback_version")]
    version: u32,
    #[serde(default)]
    pub(crate) feedback: Vec<UsageFeedback>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    followup_previews: Vec<link::PreviewSlot>,
}

impl Default for UsageFeedbackFile {
    fn default() -> Self {
        Self {
            version: FEEDBACK_VERSION,
            feedback: Vec::new(),
            followup_previews: Vec::new(),
        }
    }
}

/// 反馈提交计划：新建、只记录升级为请求返工，或幂等重复。
pub(crate) struct FeedbackPlan {
    action: FeedbackAction,
    rework_reason: Option<String>,
}

enum FeedbackAction {
    Create(UsageFeedback),
    Upgrade { index: usize, record: UsageFeedback },
    Duplicate { index: usize },
}

impl FeedbackPlan {
    /// 本次提交是否真正触发返工。
    pub(crate) fn request_rework(&self) -> bool {
        self.rework_reason.is_some()
    }

    /// 是否命中已有记录，没有创建新的记录或返工。
    pub(crate) fn is_duplicate(&self) -> bool {
        matches!(self.action, FeedbackAction::Duplicate { .. })
    }
}

/// 旧稿提交反馈前的预览：先告诉用户有没有更新版。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageFeedbackPreview {
    pub(crate) work_uid: String,
    pub(crate) run_id: String,
    pub(crate) delivery_version: String,
    pub(crate) is_old_draft: bool,
    pub(crate) newer_run_id: Option<String>,
    pub(crate) newer_delivery_version: Option<String>,
    pub(crate) newer_run_seq: Option<u64>,
    pub(crate) acceptance_verdict: Option<String>,
    pub(crate) text: String,
}

/// 原问题与新交付的对应关系。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FeedbackCorrespondence {
    pub(crate) original_run_id: String,
    pub(crate) original_delivery_version: String,
    pub(crate) follow_up_run_id: String,
    pub(crate) follow_up_delivery_version: String,
    pub(crate) follow_up_run_seq: u64,
    pub(crate) text: String,
}

/// 面向命令输出的反馈视图。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageFeedbackView {
    pub(crate) id: String,
    pub(crate) work_uid: String,
    pub(crate) run_id: String,
    pub(crate) delivery_version: String,
    pub(crate) kind: UsageIssueKind,
    pub(crate) kind_label: &'static str,
    pub(crate) expected: String,
    pub(crate) actual: String,
    pub(crate) handling: FeedbackHandling,
    pub(crate) handling_label: &'static str,
    pub(crate) recorded_at_ms: u64,
    pub(crate) old_draft: bool,
    pub(crate) newer_run_id_at_submit: Option<String>,
    pub(crate) newer_delivery_version_at_submit: Option<String>,
    pub(crate) original_acceptance: OriginalAcceptance,
    pub(crate) outcome: FeedbackOutcome,
    pub(crate) status_label: &'static str,
    pub(crate) correspondence: Option<FeedbackCorrespondence>,
    pub(crate) follow_up_evidence: Option<link::FollowupEvidence>,
    pub(crate) text: String,
}

/// 每个交付版本的实际使用状态。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeliveryUsage {
    pub(crate) run_id: String,
    pub(crate) run_seq: u64,
    pub(crate) delivery_version: String,
    pub(crate) status: &'static str,
    pub(crate) status_label: &'static str,
    pub(crate) counted_as_satisfied: bool,
    pub(crate) feedback_ids: Vec<String>,
    pub(crate) acceptance_verdict: Option<String>,
}

/// 一个 Work 的实际使用反馈总览。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageFeedbackOverview {
    pub(crate) work_uid: String,
    pub(crate) actual_use_issues: Vec<UsageFeedbackView>,
    pub(crate) delivery_defects: Vec<UsageFeedbackView>,
    pub(crate) requirement_changes: Vec<UsageFeedbackView>,
    pub(crate) deliveries: Vec<DeliveryUsage>,
    pub(crate) unknown_deliveries: usize,
    pub(crate) satisfied_deliveries: usize,
    pub(crate) text: String,
}

/// 提交反馈后的结果。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageFeedbackResponse {
    pub(crate) feedback: UsageFeedbackView,
    pub(crate) duplicate: bool,
    pub(crate) rework_requested: bool,
    pub(crate) old_draft: bool,
    pub(crate) newer_run_id_at_submit: Option<String>,
    pub(crate) newer_delivery_version_at_submit: Option<String>,
    pub(crate) text: String,
}

impl WorkEngine {
    /// 校验当前会话可写这个 Work 并返回投影后的 header。
    pub(super) async fn writable_work_header(
        &self,
        uid: &WorkUid,
    ) -> Result<WorkHeader, WorkEngineError> {
        if !self.session().has_local_work_history() {
            return Err(WorkEngineError::Refused(
                "Work history requires a local conversation.".into(),
            ));
        }
        let record = self.status_uid(uid).await?;
        if !record.is_writable_by(&self.session().session_id()) {
            return Err(WorkEngineError::Refused(
                "Work history is outside this conversation's ownership.".into(),
            ));
        }
        record.projected_header().ok_or_else(|| {
            WorkEngineError::NotFound("Work has no retained per-Run receipt history.".into())
        })
    }

    /// 记录一条实际使用反馈。只记录不启动任务；请求返工时复用同一条记录并避免重复返工。
    pub(crate) async fn submit_usage_feedback(
        &self,
        uid: &WorkUid,
        request: UsageFeedbackRequest,
    ) -> Result<UsageFeedbackResponse, WorkEngineError> {
        let header = self.writable_work_header(uid).await?;
        let root = self.ledger()?.root().to_path_buf();
        let session = self.session().session_id();
        let path = feedback_path(&root, &session, uid);
        let _lock = kiana_core::file_lock::FileLock::acquire_with_timeout(
            path.with_extension("lock"),
            Duration::from_secs(2),
        )?;
        let mut file = load_feedback_file(&root, &session, uid)?;
        let wants_rework = request.handling == FeedbackHandling::RequestRework;
        let plan =
            prepare_feedback_submission(&header, &file, request, crate::approval_broker::now_ms())?;
        let duplicate = plan.is_duplicate();
        if plan.request_rework() {
            self.ensure_execution()?;
        }
        let mut record = commit_feedback_plan(&mut file, plan)?;
        if file
            .feedback
            .iter()
            .filter(|item| item.id == record.id)
            .count()
            != 1
            || file
                .feedback
                .iter()
                .filter(|item| item.dedup_key == record.dedup_key)
                .count()
                != 1
        {
            return Err(WorkEngineError::State(
                "Feedback identity is ambiguous; review the stored records before changing them."
                    .into(),
            ));
        }
        let pending = wants_rework && record.pending_rework.is_some();
        if pending {
            self.ensure_execution()?;
        }
        if pending
            && file
                .feedback
                .iter()
                .any(|item| item.id != record.id && item.pending_rework.is_some())
        {
            return Err(WorkEngineError::Refused(
                "Another feedback rework request is awaiting confirmation.".into(),
            ));
        }
        if pending
            && !duplicate
            && header.control.review.disposition
                == crate::work_d0::control::ReviewDisposition::ChangeRequested
            && header.control.last_change.as_ref().is_none_or(|change| {
                Some(change.command_id.as_str())
                    != record
                        .pending_rework
                        .as_ref()
                        .map(|pending| pending.command_id.as_str())
            })
        {
            return Err(WorkEngineError::Refused(
                "Another change request is pending. Review it before requesting another rework."
                    .into(),
            ));
        }
        if !duplicate || pending {
            encode_feedback_file(&file)?;
            // Retry the durable write even for a duplicate pending operation:
            // a previous rename may have succeeded while directory sync failed.
            // Never change Work state until this write has fully succeeded.
            persist_feedback_file(&root, &session, uid, &file)?;
        }
        let rework_requested = if pending {
            let requested_at_ms = self
                .finish_pending_usage_rework(uid, &session, &record)
                .await?;
            let slot = file
                .feedback
                .iter_mut()
                .find(|item| item.id == record.id)
                .ok_or_else(|| {
                    WorkEngineError::State("Usage feedback changed while saving.".into())
                })?;
            slot.outcome.status = OutcomeStatus::ReworkRequested;
            slot.outcome.rework_requested_at_ms = Some(requested_at_ms);
            slot.pending_rework = None;
            record = slot.clone();
            persist_feedback_file(&root, &session, uid, &file)?;
            true
        } else {
            false
        };
        let view = project_feedback(&header, &record, &file.feedback);
        let text = response_text(&view, duplicate, rework_requested);
        Ok(UsageFeedbackResponse {
            old_draft: view.old_draft,
            newer_run_id_at_submit: view.newer_run_id_at_submit.clone(),
            newer_delivery_version_at_submit: view.newer_delivery_version_at_submit.clone(),
            feedback: view,
            duplicate,
            rework_requested,
            text,
        })
    }

    /// 查看一个 Work 的实际使用反馈、交付状态和原验收快照。
    pub(crate) async fn usage_feedback(
        &self,
        uid: &WorkUid,
    ) -> Result<UsageFeedbackOverview, WorkEngineError> {
        let header = self.writable_work_header(uid).await?;
        let root = self.ledger()?.root().to_path_buf();
        let session = self.session().session_id();
        let file = load_feedback_file(&root, &session, uid)?;
        Ok(feedback_overview_value(&header, &file))
    }

    /// 对旧稿提交反馈前先预览有没有更新版。
    pub(crate) async fn preview_usage_feedback(
        &self,
        uid: &WorkUid,
        run_id: &str,
        delivery_version: Option<&str>,
    ) -> Result<UsageFeedbackPreview, WorkEngineError> {
        let header = self.writable_work_header(uid).await?;
        let root = self.ledger()?.root().to_path_buf();
        let session = self.session().session_id();
        let file = load_feedback_file(&root, &session, uid)?;
        preview_feedback_target(&header, &file, run_id, delivery_version)
    }
}

fn terminal_runs(header: &WorkHeader) -> Vec<&WorkRecord> {
    let mut runs: Vec<&WorkRecord> = header
        .runs
        .values()
        .filter(|run| {
            run.work_id == header.work_id
                && run.parent_session_id == header.owner_conversation_id
                && run.is_terminal()
        })
        .collect();
    runs.sort_by_key(|run| run.run_seq);
    runs
}

pub(super) fn find_target_run<'a>(
    header: &'a WorkHeader,
    run_id: &str,
) -> Result<&'a WorkRecord, WorkEngineError> {
    if run_id.is_empty() || run_id.chars().count() > MAX_RUN_ID_CHARS {
        return Err(WorkEngineError::Invalid(
            "runId must not be empty or too long.".into(),
        ));
    }
    header
        .runs
        .get(run_id)
        .filter(|run| {
            run.work_id == header.work_id
                && run.parent_session_id == header.owner_conversation_id
                && run.run_id.0.as_str() == run_id
                && run.is_terminal()
        })
        .ok_or_else(|| {
            WorkEngineError::NotFound(format!("Unknown terminal Run '{run_id}' for this Work."))
        })
}

pub(super) fn normalize_version(raw: Option<&str>, fallback: &str) -> String {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => {
            let clean = safe_text(value, MAX_VERSION_CHARS).trim().to_owned();
            if clean.is_empty() {
                fallback.to_owned()
            } else {
                clean
            }
        }
        None => fallback.to_owned(),
    }
}

pub(super) fn delivery_version_for_run(run: &WorkRecord, feedback: &[UsageFeedback]) -> String {
    feedback
        .iter()
        .rev()
        .find(|record| record.run_id == run.run_id.0)
        .map(|record| record.delivery_version.clone())
        .unwrap_or_else(|| run.run_id.0.clone())
}
