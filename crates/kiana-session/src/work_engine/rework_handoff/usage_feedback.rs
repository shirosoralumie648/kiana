//! 交付后的实际使用反馈：关联当次运行与交付版本，区分交付缺陷和需求变更。
//!
//! 反馈只保存在本地 Work 账本目录下，不修改 Work 的验收记录和交付结构。
//! 没有反馈的交付维持“未知”，不能计成满意。

mod storage;
mod submission;
mod view;

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::subagent::work_store::{WorkHeader, WorkRecord};
use crate::work_d0::WorkUid;

use super::super::{WorkEngine, WorkEngineError};
use super::safe_text;

pub(super) use storage::{feedback_path, load_feedback_file, persist_feedback_file};
pub(super) use submission::{commit_feedback_plan, prepare_feedback_submission};
pub(super) use view::{
    feedback_overview_value, preview_feedback_target, project_feedback, response_text,
};

const FEEDBACK_VERSION: u32 = 1;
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
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::RecordOnly => "record_only",
            Self::RequestRework => "request_rework",
        }
    }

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
    /// 已请求返工，等待新的交付。
    ReworkRequested,
    /// 修复后的新交付已经出现。
    ReworkCompleted,
}

impl OutcomeStatus {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Recorded => "已记录",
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
    pub(crate) original_acceptance: OriginalAcceptance,
    pub(crate) outcome: FeedbackOutcome,
}

fn feedback_version() -> u32 {
    FEEDBACK_VERSION
}

/// 本地反馈文件，按会话和 Work 隔离。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageFeedbackFile {
    #[serde(default = "feedback_version")]
    version: u32,
    #[serde(default)]
    pub(crate) feedback: Vec<UsageFeedback>,
}

impl Default for UsageFeedbackFile {
    fn default() -> Self {
        Self {
            version: FEEDBACK_VERSION,
            feedback: Vec::new(),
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

    pub(crate) fn rework_reason(&self) -> Option<&str> {
        self.rework_reason.as_deref()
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
        let plan =
            prepare_feedback_submission(&header, &file, request, crate::approval_broker::now_ms())?;
        let duplicate = plan.is_duplicate();
        let rework_requested = plan.request_rework();
        let reason = plan.rework_reason().map(str::to_owned);
        if let Some(reason) = reason {
            self.rework(header.work_id, Some(reason)).await?;
        }
        let record = commit_feedback_plan(&mut file, plan)?;
        if !duplicate {
            persist_feedback_file(&root, &session, uid, &file)?;
        }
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
