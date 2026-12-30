//! Explicit owner-confirmed associations, never inferred from a later Run.
use super::submission::{complete_run_baseline, original_acceptance};
use super::{
    FeedbackHandling, OriginalAcceptance, OutcomeStatus, UsageFeedback, feedback_path,
    find_target_run, load_feedback_file, persist_feedback_file,
};
use crate::subagent::work_store::WorkHeader;
use crate::work_d0::WorkUid;
use crate::work_engine::{WorkEngine, WorkEngineError};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FollowupEvidence {
    pub(crate) run_id: String,
    pub(crate) run_seq: u64,
    pub(crate) result_digest: String,
    pub(crate) acceptance: OriginalAcceptance,
    pub(crate) acceptance_proof: Option<crate::work_d0::control::WorkAcceptanceProof>,
    pub(crate) user_confirmed: bool,
    pub(crate) association_type: String,
    pub(crate) preview_id: String,
    pub(crate) preview_digest: String,
    pub(crate) owner_epoch: u64,
    pub(crate) work_revision: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FollowupTarget {
    pub(crate) feedback_id: String,
    pub(crate) run_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FollowupConfirm {
    feedback_id: String,
    run_id: String,
    preview_id: String,
    preview_digest: String,
    confirm: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FollowupPreview {
    feedback_id: String,
    original_run_id: String,
    original_delivery_version: String,
    expected: String,
    actual: String,
    work_uid: String,
    work_revision: u64,
    evidence: FollowupEvidence,
    preview_digest: String,
    preview_id: String,
    historical: bool,
    text: &'static str,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PreviewSlot {
    pub(super) id: String,
    feedback_id: String,
    digest: String,
    owner_epoch: u64,
    created_at_ms: u64,
}

impl PreviewSlot {
    pub(super) fn valid(&self) -> bool {
        uuid::Uuid::parse_str(&self.id).is_ok_and(|id| !id.is_nil() && id.to_string() == self.id)
            && !self.feedback_id.is_empty()
            && self.created_at_ms > 0
            && self.digest.len() == 64
            && self
                .digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }
}

fn digest(value: &serde_json::Value) -> String {
    crate::subagent::result::sha256_hex(kiana_json::stringify_native(value).as_bytes())
}

pub(in crate::work_engine::rework_handoff) fn preview(
    header: &WorkHeader,
    record: &UsageFeedback,
    run_id: &str,
) -> Result<FollowupPreview, WorkEngineError> {
    if record.pending_rework.is_some()
        || record.handling != FeedbackHandling::RequestRework
        || record.outcome.status != OutcomeStatus::ReworkRequested
        || record.outcome.rework_requested_at_ms.is_none()
        || record.complete_run_baseline.is_none()
        || record.rework_owner_epoch != Some(header.owner_epoch)
        || complete_run_baseline(header).is_none()
    {
        return Err(WorkEngineError::Refused(
            "Feedback has no confirmed rework and baseline.".into(),
        ));
    }
    let original = find_target_run(header, &record.run_id)?;
    let target = find_target_run(header, run_id)?;
    let baseline = record.complete_run_baseline.unwrap_or(0);
    if baseline == 0
        || original.run_seq > baseline
        || target.run_seq <= baseline
        || target.run_id == original.run_id
    {
        return Err(WorkEngineError::Refused(
            "The selected Run is not after the retained feedback baseline.".into(),
        ));
    }
    let result = target
        .terminal_result()
        .filter(|r| r.work_id == header.work_id && r.run_id.as_ref() == Some(&target.run_id))
        .ok_or_else(|| {
            WorkEngineError::Refused("The selected Run has no matching terminal result.".into())
        })?;
    let result_value = serde_json::to_value(result).map_err(std::io::Error::other)?;
    let result_digest = digest(&serde_json::json!([
        header.work_uid,
        target.run_id.0,
        result_value
    ]));
    let evidence = FollowupEvidence {
        run_id: target.run_id.0.clone(),
        run_seq: target.run_seq,
        result_digest,
        acceptance: original_acceptance(header, target),
        acceptance_proof: header
            .control
            .acceptance
            .proof
            .as_ref()
            .filter(|proof| proof.run_id.as_deref() == Some(target.run_id.0.as_str()))
            .cloned(),
        user_confirmed: false,
        association_type: "user_declared".into(),
        preview_id: String::new(),
        preview_digest: String::new(),
        owner_epoch: header.owner_epoch,
        work_revision: header.revision,
    };
    let fingerprint = digest(&serde_json::json!([
        record.id,
        record.work_uid,
        record.run_id,
        record.delivery_version,
        record.kind,
        record.expected,
        record.actual,
        record.handling,
        record.baseline_tip_run_id,
        record.baseline_tip_run_seq,
        record.complete_run_baseline,
        record.rework_owner_epoch,
        record.outcome.rework_requested_at_ms
    ]));
    let preview_digest = digest(&serde_json::json!([
        header.work_uid,
        header.owner_epoch,
        header.revision,
        fingerprint,
        evidence
    ]));
    Ok(FollowupPreview {
        feedback_id: record.id.clone(),
        original_run_id: record.run_id.clone(),
        original_delivery_version: record.delivery_version.clone(),
        expected: record.expected.clone(),
        actual: record.actual.clone(),
        work_uid: header.work_uid.clone(),
        work_revision: header.revision,
        evidence,
        preview_digest,
        preview_id: String::new(),
        historical: false,
        text: "请核对原反馈和后继运行证据；确认仅记录你的关联声明，不证明因果、文件版本或修复成功。",
    })
}

fn load_locked<T>(
    session: &str,
    root: &std::path::Path,
    uid: &WorkUid,
    action: impl FnOnce(&mut super::UsageFeedbackFile) -> Result<T, WorkEngineError>,
) -> Result<T, WorkEngineError> {
    let path = feedback_path(root, session, uid);
    let _lock =
        kiana_core::file_lock::FileLock::try_acquire_exclusive(path.with_extension("lock"))?
            .ok_or_else(|| WorkEngineError::Refused("Feedback store is busy; retry.".into()))?;
    let mut file = load_feedback_file(root, session, uid)?;
    action(&mut file)
}

fn unique_record<'a>(
    file: &'a super::UsageFeedbackFile,
    id: &str,
) -> Result<&'a UsageFeedback, WorkEngineError> {
    let mut found = file.feedback.iter().filter(|item| item.id == id);
    let record = found
        .next()
        .ok_or_else(|| WorkEngineError::NotFound("Feedback not found.".into()))?;
    if found.next().is_some() {
        return Err(WorkEngineError::State(
            "Feedback identity is ambiguous.".into(),
        ));
    }
    Ok(record)
}

impl WorkEngine {
    pub(crate) async fn preview_feedback_followup(
        &self,
        uid: &WorkUid,
        target: FollowupTarget,
    ) -> Result<FollowupPreview, WorkEngineError> {
        self.ensure_execution()?;
        let uid = uid.clone();
        super::super::owner_guard::with_owner(self, &uid.clone(), move |header, session, root| {
            load_locked(&session, &root, &uid, |file| {
                let record = unique_record(file, &target.feedback_id)?;
                if record.follow_up_evidence.is_some() {
                    return Err(WorkEngineError::Refused(
                        "Feedback already has an association.".into(),
                    ));
                }
                let mut result = preview(&header, record, &target.run_id)?;
                let now = crate::approval_broker::now_ms();
                file.followup_previews
                    .retain(|slot| now.saturating_sub(slot.created_at_ms) < 86_400_000);
                if file.followup_previews.len() >= 128 {
                    return Err(WorkEngineError::Refused(
                        "Too many pending previews.".into(),
                    ));
                }
                let id = uuid::Uuid::new_v4().to_string();
                if file.followup_previews.iter().any(|slot| slot.id == id)
                    || file.feedback.iter().any(|item| {
                        item.follow_up_evidence
                            .as_ref()
                            .is_some_and(|saved| saved.preview_id == id)
                    })
                {
                    return Err(WorkEngineError::State("Preview identity collision.".into()));
                }
                file.followup_previews.push(PreviewSlot {
                    id: id.clone(),
                    feedback_id: target.feedback_id,
                    digest: result.preview_digest.clone(),
                    owner_epoch: header.owner_epoch,
                    created_at_ms: now,
                });
                persist_feedback_file(&root, &session, &uid, file)?;
                result.preview_id = id;
                Ok(result)
            })
        })
        .await
    }

    pub(crate) async fn confirm_feedback_followup(
        &self,
        uid: &WorkUid,
        request: FollowupConfirm,
    ) -> Result<FollowupPreview, WorkEngineError> {
        if !request.confirm {
            return Err(WorkEngineError::Refused(
                "Explicit confirmation is required.".into(),
            ));
        }
        self.ensure_execution()?;
        let uid = uid.clone();
        super::super::owner_guard::with_owner(self, &uid.clone(), move |header, session, root| {
            load_locked(&session, &root, &uid, |file| {
                let record = unique_record(file, &request.feedback_id)?;
                if let Some(saved) = &record.follow_up_evidence {
                    if saved.preview_id != request.preview_id
                        || saved.preview_digest != request.preview_digest
                        || saved.run_id != request.run_id
                        || saved.owner_epoch != header.owner_epoch
                    {
                        return Err(WorkEngineError::Refused(
                            "Feedback already has a different association.".into(),
                        ));
                    }
                    let result = FollowupPreview {
                        feedback_id: record.id.clone(),
                        original_run_id: record.run_id.clone(),
                        original_delivery_version: record.delivery_version.clone(),
                        expected: record.expected.clone(),
                        actual: record.actual.clone(),
                        work_uid: header.work_uid.clone(),
                        work_revision: saved.work_revision,
                        evidence: saved.clone(),
                        preview_digest: saved.preview_digest.clone(),
                        preview_id: saved.preview_id.clone(),
                        historical: true,
                        text: "已保存的历史关联声明和当时证据，不代表当前验收。",
                    };
                    persist_feedback_file(&root, &session, &uid, file)?;
                    return Ok(result);
                }
                let mut result = preview(&header, record, &request.run_id)?;
                let now = crate::approval_broker::now_ms();
                let slots: Vec<_> = file
                    .followup_previews
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| slot.id == request.preview_id)
                    .collect();
                if slots.len() != 1
                    || slots[0].1.feedback_id != request.feedback_id
                    || slots[0].1.digest != request.preview_digest
                    || result.preview_digest != request.preview_digest
                    || slots[0].1.owner_epoch != header.owner_epoch
                    || now < slots[0].1.created_at_ms
                    || now - slots[0].1.created_at_ms >= 86_400_000
                {
                    return Err(WorkEngineError::Refused(
                        "Preview is missing, changed or expired; review it again.".into(),
                    ));
                }
                let index = slots[0].0;
                result.preview_id = request.preview_id.clone();
                result.evidence.user_confirmed = true;
                result.evidence.preview_id = request.preview_id;
                result.evidence.preview_digest = request.preview_digest;
                file.followup_previews.remove(index);
                let record = file
                    .feedback
                    .iter_mut()
                    .find(|item| item.id == request.feedback_id)
                    .ok_or_else(|| WorkEngineError::NotFound("Feedback not found.".into()))?;
                record.follow_up_evidence = Some(result.evidence.clone());
                persist_feedback_file(&root, &session, &uid, file)?;
                Ok(result)
            })
        })
        .await
    }
}
