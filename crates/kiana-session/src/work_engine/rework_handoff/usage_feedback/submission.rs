//! 实际使用反馈的校验、去重与提交计划。

use crate::subagent::work_store::{WorkHeader, WorkRecord};
use crate::work_engine::WorkEngineError;

use super::super::safe_text;
use super::{
    FeedbackAction, FeedbackHandling, FeedbackOutcome, FeedbackPlan, MAX_CRITERIA,
    MAX_CRITERION_CHARS, MAX_FEEDBACK_RECORDS, MAX_REASON_CHARS, MAX_TEXT_CHARS,
    OriginalAcceptance, OutcomeStatus, PendingRework, UsageFeedback, UsageFeedbackFile,
    UsageFeedbackRequest, UsageIssueKind, delivery_version_for_run, find_target_run,
    normalize_version, terminal_runs,
};

fn required_text(raw: &str, field: &str) -> Result<String, WorkEngineError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(WorkEngineError::Invalid(format!(
            "{field} must not be empty."
        )));
    }
    if raw.chars().count() > MAX_TEXT_CHARS {
        return Err(WorkEngineError::Invalid(format!(
            "{field} exceeds {MAX_TEXT_CHARS} characters."
        )));
    }
    // Preserve ordinary formatting while retaining the existing secret and terminal-control protections.
    let clean: String = super::super::redact_secrets(raw)
        .0
        .chars()
        .filter(|ch| *ch == '\n' || !ch.is_control())
        .take(MAX_TEXT_CHARS)
        .collect();
    let clean = super::super::redact_secrets(&clean).0;
    if clean.trim().is_empty() {
        return Err(WorkEngineError::Invalid(format!(
            "{field} must contain visible text."
        )));
    }
    Ok(clean)
}

fn dedup_key(
    work_uid: &str,
    run_id: &str,
    delivery_version: &str,
    kind: UsageIssueKind,
    expected: &str,
    actual: &str,
) -> String {
    crate::subagent::result::sha256_json(&serde_json::json!([
        work_uid,
        run_id,
        delivery_version,
        kind.as_str(),
        expected,
        actual
    ]))
}

fn rework_reason(kind: UsageIssueKind, expected: &str, actual: &str) -> String {
    safe_text(
        &format!(
            "实际使用遇到问题（{}）：预期：{}；实际：{}",
            kind.label(),
            expected,
            actual
        ),
        MAX_REASON_CHARS,
    )
}

pub(super) fn original_acceptance(header: &WorkHeader, run: &WorkRecord) -> OriginalAcceptance {
    let result = run.terminal_result().filter(|result| {
        result.work_id == header.work_id && result.run_id.as_ref() == Some(&run.run_id)
    });
    let proof = header
        .control
        .acceptance
        .proof
        .as_ref()
        .filter(|proof| proof.run_id.as_deref() == Some(run.run_id.0.as_str()));
    let report_status = result
        .and_then(|result| result.acceptance.as_ref())
        .map(|acceptance| match acceptance.report.status {
            crate::acceptance::AcceptanceStatus::Passed => "passed",
            crate::acceptance::AcceptanceStatus::Failed => "failed",
            crate::acceptance::AcceptanceStatus::Unverified => "unverified",
        });
    OriginalAcceptance {
        lifecycle: if header.tip_run().is_some_and(|tip| tip.run_id == run.run_id) {
            header.state.as_str().to_owned()
        } else {
            "unknown".to_owned()
        },
        run_terminal: result
            .map(|result| result.terminal.status().to_owned())
            .unwrap_or_else(|| "none".to_owned()),
        verdict: proof.map(|proof| proof.verdict.as_str().to_owned()),
        report_status: report_status.map(str::to_owned),
        workspace_revision: proof.and_then(|proof| proof.workspace_revision.clone()),
        reasons: proof
            .map(|proof| {
                proof
                    .reasons
                    .iter()
                    .take(16)
                    .map(|reason| safe_text(reason, MAX_CRITERION_CHARS))
                    .collect()
            })
            .unwrap_or_default(),
        decided_at_ms: proof.map(|proof| proof.decided_at_ms),
        proof_run_id: proof.and_then(|proof| proof.run_id.clone()),
        acceptance_criteria: run
            .request
            .acceptance_criteria
            .iter()
            .take(MAX_CRITERIA)
            .map(|criterion| safe_text(criterion, MAX_CRITERION_CHARS))
            .collect(),
    }
}

pub(super) fn complete_run_baseline(header: &WorkHeader) -> Option<u64> {
    let mut sequences = std::collections::BTreeSet::new();
    if header.runs.is_empty()
        || header.runs.iter().any(|(id, run)| {
            run.run_seq == 0
                || !sequences.insert(run.run_seq)
                || id != &run.run_id.0
                || run.work_id != header.work_id
                || run.parent_session_id != header.owner_conversation_id
        })
    {
        return None;
    }
    header.runs.values().map(|run| run.run_seq).max()
}

pub(in crate::work_engine::rework_handoff) fn prepare_feedback_submission(
    header: &WorkHeader,
    file: &UsageFeedbackFile,
    request: UsageFeedbackRequest,
    now_ms: u64,
) -> Result<FeedbackPlan, WorkEngineError> {
    let run_id = request.run_id.trim().to_owned();
    let target = find_target_run(header, &run_id)?;
    let delivery_version = normalize_version(request.delivery_version.as_deref(), &target.run_id.0);
    let kind = request.kind;
    let expected = required_text(&request.expected, "expected")?;
    let actual = required_text(&request.actual, "actual")?;
    let handling = request.handling;
    let key = dedup_key(
        &header.work_uid,
        &target.run_id.0,
        &delivery_version,
        kind,
        safe_text(request.expected.trim(), MAX_TEXT_CHARS).trim(),
        safe_text(request.actual.trim(), MAX_TEXT_CHARS).trim(),
    );
    let runs = terminal_runs(header);
    let latest = runs.last().copied();
    let newer = runs
        .iter()
        .rev()
        .find(|run| run.run_seq > target.run_seq)
        .copied();
    if let Some((index, existing)) = file
        .feedback
        .iter()
        .enumerate()
        .find(|(_, record)| record.dedup_key == key)
    {
        if existing.handling == FeedbackHandling::RecordOnly
            && handling == FeedbackHandling::RequestRework
        {
            let reason = rework_reason(kind, &expected, &actual);
            let mut record = existing.clone();
            record.handling = FeedbackHandling::RequestRework;
            record.outcome.status = OutcomeStatus::ReworkPending;
            record.pending_rework = Some(PendingRework {
                command_id: format!("usage-feedback:{}", record.id),
                expected_revision: header.revision,
                owner_epoch: header.owner_epoch,
            });
            record.outcome.rework_reason = Some(reason.clone());
            record.outcome.rework_requested_at_ms = None;
            record.outcome.follow_up_run_id = None;
            record.outcome.follow_up_delivery_version = None;
            record.outcome.follow_up_run_seq = None;
            record.baseline_tip_run_id = latest.map(|run| run.run_id.0.clone());
            record.baseline_tip_run_seq = latest.map(|run| run.run_seq).unwrap_or(0);
            record.complete_run_baseline = complete_run_baseline(header);
            record.rework_owner_epoch = Some(header.owner_epoch);
            return Ok(FeedbackPlan {
                action: FeedbackAction::Upgrade { index, record },
                rework_reason: Some(reason),
            });
        }
        return Ok(FeedbackPlan {
            action: FeedbackAction::Duplicate { index },
            rework_reason: None,
        });
    }
    if file.feedback.len() >= MAX_FEEDBACK_RECORDS {
        return Err(WorkEngineError::Invalid(
            "Too many usage feedback records for this Work.".into(),
        ));
    }
    let reason = (handling == FeedbackHandling::RequestRework)
        .then(|| rework_reason(kind, &expected, &actual));
    let newer_version = newer.map(|run| delivery_version_for_run(run, &file.feedback));
    let id = uuid::Uuid::new_v4().to_string();
    let pending_rework = reason.as_ref().map(|_| PendingRework {
        command_id: format!("usage-feedback:{id}"),
        expected_revision: header.revision,
        owner_epoch: header.owner_epoch,
    });
    let record = UsageFeedback {
        id,
        work_uid: header.work_uid.clone(),
        run_id: target.run_id.0.clone(),
        delivery_version,
        kind,
        expected,
        actual,
        handling,
        dedup_key: key,
        recorded_at_ms: now_ms,
        old_draft: newer.is_some(),
        newer_run_id_at_submit: newer.map(|run| run.run_id.0.clone()),
        newer_delivery_version_at_submit: newer_version,
        baseline_tip_run_id: latest.map(|run| run.run_id.0.clone()),
        baseline_tip_run_seq: latest.map(|run| run.run_seq).unwrap_or(0),
        complete_run_baseline: complete_run_baseline(header),
        rework_owner_epoch: (handling == FeedbackHandling::RequestRework)
            .then_some(header.owner_epoch),
        original_acceptance: original_acceptance(header, target),
        outcome: FeedbackOutcome {
            status: if handling == FeedbackHandling::RequestRework {
                OutcomeStatus::ReworkPending
            } else {
                OutcomeStatus::Recorded
            },
            rework_reason: reason.clone(),
            rework_requested_at_ms: None,
            follow_up_run_id: None,
            follow_up_delivery_version: None,
            follow_up_run_seq: None,
        },
        pending_rework,
        follow_up_evidence: None,
    };
    Ok(FeedbackPlan {
        action: FeedbackAction::Create(record),
        rework_reason: reason,
    })
}

pub(in crate::work_engine::rework_handoff) fn commit_feedback_plan(
    file: &mut UsageFeedbackFile,
    plan: FeedbackPlan,
) -> Result<UsageFeedback, WorkEngineError> {
    match plan.action {
        FeedbackAction::Create(record) => {
            if file.feedback.len() >= MAX_FEEDBACK_RECORDS {
                return Err(WorkEngineError::Invalid(
                    "Too many usage feedback records for this Work.".into(),
                ));
            }
            file.feedback.push(record.clone());
            Ok(record)
        }
        FeedbackAction::Upgrade { index, record } => {
            let slot = file.feedback.get_mut(index).ok_or_else(|| {
                WorkEngineError::State("Usage feedback changed while saving.".into())
            })?;
            *slot = record.clone();
            Ok(record)
        }
        FeedbackAction::Duplicate { index } => {
            file.feedback.get(index).cloned().ok_or_else(|| {
                WorkEngineError::State("Usage feedback changed while saving.".into())
            })
        }
    }
}
