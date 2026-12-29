//! Local, explicitly confirmed feedback. The Work and feedback locks bind the
//! displayed delivery preview to the record saved by the interactive client.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UiFeedbackTarget {
    run_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UiFeedbackConfirmation {
    preview_digest: String,
    feedback: UsageFeedbackRequest,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UiFeedbackPreview {
    pub(in crate::work_engine::rework_handoff) preview_digest: String,
    is_old_draft: bool,
    newer_run_id: Option<String>,
    objective: String,
    finished_at_ms: Option<u64>,
    terminal_status: Option<String>,
    acceptance_verdict: Option<String>,
}

fn locked<T>(
    root: &std::path::Path,
    session: &str,
    uid: &WorkUid,
    action: impl FnOnce(&mut UsageFeedbackFile) -> Result<T, WorkEngineError>,
) -> Result<T, WorkEngineError> {
    let path = feedback_path(root, session, uid);
    let _lock =
        kiana_core::file_lock::FileLock::try_acquire_exclusive(path.with_extension("lock"))?
            .ok_or_else(|| WorkEngineError::Refused("Feedback store is busy; retry.".into()))?;
    let mut file = load_feedback_file(root, session, uid)?;
    action(&mut file)
}

pub(in crate::work_engine::rework_handoff) fn preview(
    header: &WorkHeader,
    file: &UsageFeedbackFile,
    run_id: &str,
) -> Result<UiFeedbackPreview, WorkEngineError> {
    let view = preview_feedback_target(header, file, run_id, None)?;
    let run = find_target_run(header, run_id.trim())?;
    let objective = safe_text(&header.objective, 512);
    let finished_at_ms = run.terminal_result().map(|result| result.finished_at_ms);
    let terminal_status = run
        .terminal_result()
        .map(|result| result.terminal.status().to_owned());
    let digest = crate::subagent::result::sha256_json(&serde_json::json!([
        header.work_uid,
        header.revision,
        header.owner_epoch,
        view,
        objective,
        finished_at_ms,
        terminal_status
    ]));
    Ok(UiFeedbackPreview {
        preview_digest: digest,
        is_old_draft: view.is_old_draft,
        newer_run_id: view.newer_run_id,
        acceptance_verdict: view.acceptance_verdict,
        objective,
        finished_at_ms,
        terminal_status,
    })
}

pub(in crate::work_engine::rework_handoff) fn prepare_confirmed(
    header: &WorkHeader,
    file: &mut UsageFeedbackFile,
    request: UsageFeedbackRequest,
    digest: &str,
) -> Result<(UsageFeedback, bool), WorkEngineError> {
    if preview(header, file, &request.run_id)?.preview_digest != digest {
        return Err(WorkEngineError::Refused(
            "交付或权限已变化，请重新核对反馈。".into(),
        ));
    }
    let plan =
        prepare_feedback_submission(header, file, request, crate::approval_broker::now_ms())?;
    let duplicate = plan.is_duplicate();
    let record = commit_feedback_plan(file, plan)?;
    Ok((record, duplicate))
}

impl WorkEngine {
    pub(crate) async fn preview_ui_feedback(
        &self,
        uid: &WorkUid,
        target: UiFeedbackTarget,
    ) -> Result<UiFeedbackPreview, WorkEngineError> {
        let uid = uid.clone();
        super::super::owner_guard::with_owner(self, &uid.clone(), move |header, session, root| {
            locked(&root, &session, &uid, |file| {
                preview(&header, file, &target.run_id)
            })
        })
        .await
    }

    pub(crate) async fn confirm_ui_feedback(
        &self,
        uid: &WorkUid,
        confirmation: UiFeedbackConfirmation,
    ) -> Result<UsageFeedbackResponse, WorkEngineError> {
        let request = confirmation.feedback;
        if request.handling == FeedbackHandling::RequestRework {
            self.ensure_execution()?;
        }
        if request.delivery_version.is_some() {
            return Err(WorkEngineError::Invalid(
                "Unexpected delivery version.".into(),
            ));
        }
        let wants_rework = request.handling == FeedbackHandling::RequestRework;
        let action_request = request.clone();
        let uid = uid.clone();
        let action_uid = uid.clone();
        let (header, record, duplicate, pending) =
            super::super::owner_guard::with_owner(self, &uid, move |header, session, root| {
                locked(&root, &session, &action_uid, |file| {
                    let (record, duplicate) = prepare_confirmed(
                        &header,
                        file,
                        action_request,
                        &confirmation.preview_digest,
                    )?;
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
                            "Feedback identity is ambiguous.".into(),
                        ));
                    }
                    let pending = wants_rework && record.pending_rework.is_some();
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
                                    .map(|item| item.command_id.as_str())
                        })
                    {
                        return Err(WorkEngineError::Refused(
                            "Another change request is pending.".into(),
                        ));
                    }
                    if !duplicate || pending {
                        encode_feedback_file(file)?;
                        persist_feedback_file(&root, &session, &action_uid, file)?;
                    }
                    Ok((header, record, duplicate, pending))
                })
            })
            .await?;
        if pending {
            let mut response = self.submit_usage_feedback(&uid, request).await?;
            response.duplicate = duplicate;
            response.text = response_text(&response.feedback, duplicate, response.rework_requested);
            return Ok(response);
        }
        let view = project_feedback(&header, &record, &[]);
        Ok(UsageFeedbackResponse {
            old_draft: view.old_draft,
            newer_run_id_at_submit: view.newer_run_id_at_submit.clone(),
            newer_delivery_version_at_submit: view.newer_delivery_version_at_submit.clone(),
            text: response_text(&view, duplicate, false),
            feedback: view,
            duplicate,
            rework_requested: false,
        })
    }
}
