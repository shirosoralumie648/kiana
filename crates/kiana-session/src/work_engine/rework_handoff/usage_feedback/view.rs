//! 实际使用反馈的视图、预览、总览以及原问题与新交付的对应关系。

use crate::subagent::work_store::WorkHeader;
use crate::work_engine::WorkEngineError;

use super::{
    DeliveryUsage, FeedbackCorrespondence, FeedbackHandling, OutcomeStatus, UsageFeedback,
    UsageFeedbackFile, UsageFeedbackOverview, UsageFeedbackPreview, UsageFeedbackView,
    UsageIssueKind, delivery_version_for_run, find_target_run, normalize_version, terminal_runs,
};

pub(in crate::work_engine::rework_handoff) fn project_feedback(
    header: &WorkHeader,
    record: &UsageFeedback,
    all: &[UsageFeedback],
) -> UsageFeedbackView {
    let mut outcome = record.outcome.clone();
    let mut correspondence = None;
    if record.handling == FeedbackHandling::RequestRework {
        let runs = terminal_runs(header);
        let follow_up = runs
            .iter()
            .filter(|run| run.run_seq > record.baseline_tip_run_seq)
            .min_by_key(|run| run.run_seq)
            .copied();
        if let Some(run) = follow_up {
            let version = delivery_version_for_run(run, all);
            outcome.status = OutcomeStatus::ReworkCompleted;
            outcome.follow_up_run_id = Some(run.run_id.0.clone());
            outcome.follow_up_delivery_version = Some(version.clone());
            outcome.follow_up_run_seq = Some(run.run_seq);
            correspondence = Some(FeedbackCorrespondence {
                original_run_id: record.run_id.clone(),
                original_delivery_version: record.delivery_version.clone(),
                follow_up_run_id: run.run_id.0.clone(),
                follow_up_delivery_version: version.clone(),
                follow_up_run_seq: run.run_seq,
                text: format!(
                    "原问题对应新交付：{}@{} → {}@{}",
                    record.run_id, record.delivery_version, run.run_id.0, version
                ),
            });
        }
    }
    let status_label = outcome.status.label();
    let draft_note = if record.old_draft {
        "；提交时是旧稿，已有更新版"
    } else {
        ""
    };
    let correspondence_text = correspondence
        .as_ref()
        .map(|item| format!("；{}", item.text))
        .unwrap_or_default();
    let text = format!(
        "实际使用遇到问题：{}（{}，{}@{}）；预期：{}；实际：{}；后续处理结果：{}{}{}",
        record.kind.label(),
        record.handling.label(),
        record.run_id,
        record.delivery_version,
        record.expected,
        record.actual,
        status_label,
        draft_note,
        correspondence_text,
    );
    UsageFeedbackView {
        id: record.id.clone(),
        work_uid: record.work_uid.clone(),
        run_id: record.run_id.clone(),
        delivery_version: record.delivery_version.clone(),
        kind: record.kind,
        kind_label: record.kind.label(),
        expected: record.expected.clone(),
        actual: record.actual.clone(),
        handling: record.handling,
        handling_label: record.handling.label(),
        recorded_at_ms: record.recorded_at_ms,
        old_draft: record.old_draft,
        newer_run_id_at_submit: record.newer_run_id_at_submit.clone(),
        newer_delivery_version_at_submit: record.newer_delivery_version_at_submit.clone(),
        original_acceptance: record.original_acceptance.clone(),
        outcome,
        status_label,
        correspondence,
        text,
    }
}

pub(in crate::work_engine::rework_handoff) fn preview_feedback_target(
    header: &WorkHeader,
    file: &UsageFeedbackFile,
    run_id: &str,
    delivery_version: Option<&str>,
) -> Result<UsageFeedbackPreview, WorkEngineError> {
    let target = find_target_run(header, run_id.trim())?;
    let version = normalize_version(delivery_version, &target.run_id.0);
    let runs = terminal_runs(header);
    let newer = runs
        .iter()
        .rev()
        .find(|run| run.run_seq > target.run_seq)
        .copied();
    let newer_version = newer.map(|run| delivery_version_for_run(run, &file.feedback));
    let is_old_draft = newer.is_some();
    let text = if let (Some(run), Some(newer_version)) = (newer, newer_version.as_deref()) {
        format!(
            "实际使用遇到问题：旧稿是否有更新版：有（{}@{}，runSeq {}）。反馈仍会关联旧稿 {}@{}；只记录不会启动任务，选择请求返工会按旧稿反馈发起返工。",
            run.run_id.0, newer_version, run.run_seq, target.run_id.0, version
        )
    } else {
        format!(
            "实际使用遇到问题：旧稿是否有更新版：没有。反馈将关联当前最新交付 {}@{}。",
            target.run_id.0, version
        )
    };
    Ok(UsageFeedbackPreview {
        work_uid: header.work_uid.clone(),
        run_id: target.run_id.0.clone(),
        delivery_version: version,
        is_old_draft,
        newer_run_id: newer.map(|run| run.run_id.0.clone()),
        newer_delivery_version: newer_version,
        newer_run_seq: newer.map(|run| run.run_seq),
        acceptance_verdict: header
            .control
            .acceptance
            .proof
            .as_ref()
            .filter(|proof| proof.run_id.as_deref() == Some(target.run_id.0.as_str()))
            .map(|proof| proof.verdict.as_str().to_owned()),
        text,
    })
}

pub(in crate::work_engine::rework_handoff) fn feedback_overview_value(
    header: &WorkHeader,
    file: &UsageFeedbackFile,
) -> UsageFeedbackOverview {
    let actual_use_issues: Vec<UsageFeedbackView> = file
        .feedback
        .iter()
        .map(|record| project_feedback(header, record, &file.feedback))
        .collect();
    let delivery_defects: Vec<UsageFeedbackView> = actual_use_issues
        .iter()
        .filter(|view| view.kind == UsageIssueKind::DeliveryDefect)
        .cloned()
        .collect();
    let requirement_changes: Vec<UsageFeedbackView> = actual_use_issues
        .iter()
        .filter(|view| view.kind == UsageIssueKind::RequirementChange)
        .cloned()
        .collect();
    let runs = terminal_runs(header);
    let deliveries: Vec<DeliveryUsage> = runs
        .iter()
        .map(|run| {
            let run_id = run.run_id.0.clone();
            let related: Vec<&UsageFeedbackView> = actual_use_issues
                .iter()
                .filter(|view| view.run_id == run_id)
                .collect();
            let (status, status_label) = if related
                .iter()
                .any(|view| view.outcome.status == OutcomeStatus::ReworkCompleted)
            {
                ("rework_completed", "实际使用遇到问题（返工已完成）")
            } else if related
                .iter()
                .any(|view| view.outcome.status == OutcomeStatus::ReworkRequested)
            {
                ("rework_requested", "实际使用遇到问题（已请求返工）")
            } else if !related.is_empty() {
                ("issue_recorded", "实际使用遇到问题（已记录）")
            } else {
                ("unknown", "未知（不计为满意）")
            };
            DeliveryUsage {
                run_id: run_id.clone(),
                run_seq: run.run_seq,
                delivery_version: delivery_version_for_run(run, &file.feedback),
                status,
                status_label,
                counted_as_satisfied: false,
                feedback_ids: related.iter().map(|view| view.id.clone()).collect(),
                acceptance_verdict: header
                    .control
                    .acceptance
                    .proof
                    .as_ref()
                    .filter(|proof| proof.run_id.as_deref() == Some(run_id.as_str()))
                    .map(|proof| proof.verdict.as_str().to_owned()),
            }
        })
        .collect();
    let unknown_deliveries = deliveries
        .iter()
        .filter(|delivery| delivery.status == "unknown")
        .count();
    let satisfied_deliveries = deliveries
        .iter()
        .filter(|delivery| delivery.counted_as_satisfied)
        .count();
    let text = format!(
        "实际使用遇到问题：共 {} 条反馈（交付缺陷 {} 条，需求变更 {} 条）；未知（不计为满意）：{} 个交付；实际使用遇到问题：{} 个交付；满意：{} 个交付（没有反馈不计为满意）。",
        actual_use_issues.len(),
        delivery_defects.len(),
        requirement_changes.len(),
        unknown_deliveries,
        deliveries.len().saturating_sub(unknown_deliveries),
        satisfied_deliveries,
    );
    UsageFeedbackOverview {
        work_uid: header.work_uid.clone(),
        actual_use_issues,
        delivery_defects,
        requirement_changes,
        deliveries,
        unknown_deliveries,
        satisfied_deliveries,
        text,
    }
}

pub(in crate::work_engine::rework_handoff) fn response_text(
    view: &UsageFeedbackView,
    duplicate: bool,
    rework_requested: bool,
) -> String {
    let old_draft_text = if view.old_draft {
        match (
            view.newer_run_id_at_submit.as_deref(),
            view.newer_delivery_version_at_submit.as_deref(),
        ) {
            (Some(run), Some(version)) => format!("旧稿是否有更新版：有（{run}@{version}）"),
            (Some(run), None) => format!("旧稿是否有更新版：有（{run}）"),
            _ => "旧稿是否有更新版：有".to_owned(),
        }
    } else {
        "旧稿是否有更新版：没有".to_owned()
    };
    let prefix = if duplicate {
        "重复提交：未创建新的记录或返工。"
    } else if rework_requested {
        "已记录实际使用遇到问题并请求返工。"
    } else {
        "已记录实际使用遇到问题（只记录，不启动任务）。"
    };
    format!("{prefix}{old_draft_text}；{}", view.text)
}
