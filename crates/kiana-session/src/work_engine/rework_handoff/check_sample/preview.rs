//! Bind an explicit save to a recent preview without storing the draft first.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{
    CheckSample, CheckSampleDraft, CheckSampleFile, CheckSampleSaveRequest, MAX_SAMPLES,
    WorkEngineError, WorkUid, load_samples_file, normalize_draft, persist_samples_file,
    samples_path, try_sample_lock, validate_draft,
};

const MAX_PREVIEWS: usize = 128;
const PREVIEW_TTL_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PreviewReceipt {
    id: String,
    work_uid: String,
    owner_epoch: u64,
    work_revision: u64,
    #[serde(default)]
    source_run_digest: Option<String>,
    draft_digest: String,
    created_at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CompletedPreview {
    id: String,
    work_uid: String,
    owner_epoch: u64,
    work_revision: u64,
    #[serde(default)]
    source_run_digest: Option<String>,
    draft_digest: String,
    pub(super) sample_id: String,
}

fn digest(id: &str, uid: &WorkUid, epoch: u64, draft: &CheckSampleDraft) -> String {
    let value = serde_json::json!([id, uid.as_str(), epoch, draft]);
    crate::subagent::result::sha256_hex(kiana_json::stringify_native(&value).as_bytes())
}

fn validate_source_binding(
    draft: &CheckSampleDraft,
    source_run_digest: Option<&str>,
) -> Result<(), WorkEngineError> {
    if draft.source_run_id.is_some() != source_run_digest.is_some() {
        return Err(WorkEngineError::State(
            "The source Run identity is unavailable.".into(),
        ));
    }
    Ok(())
}

fn current(created: u64, now: u64) -> bool {
    now.checked_sub(created)
        .is_some_and(|age| age <= PREVIEW_TTL_MS)
}

pub(in crate::work_engine::rework_handoff) struct SamplePreviewContext<'a> {
    pub(in crate::work_engine::rework_handoff) uid: &'a WorkUid,
    pub(in crate::work_engine::rework_handoff) owner_epoch: u64,
    pub(in crate::work_engine::rework_handoff) work_revision: u64,
    pub(in crate::work_engine::rework_handoff) source_run_digest: Option<&'a str>,
    pub(in crate::work_engine::rework_handoff) now_ms: u64,
}

pub(in crate::work_engine::rework_handoff) fn preview_check_sample_file(
    root: &Path,
    session: &str,
    context: SamplePreviewContext<'_>,
    draft: &CheckSampleDraft,
) -> Result<String, WorkEngineError> {
    let SamplePreviewContext {
        uid,
        owner_epoch,
        work_revision,
        source_run_digest,
        now_ms,
    } = context;
    validate_draft(draft)?;
    validate_source_binding(draft, source_run_digest)?;
    let path = samples_path(root, session);
    let _lock = try_sample_lock(&path)?;
    let mut file = load_samples_file(root, session)?;
    file.previews
        .retain(|item| current(item.created_at_ms, now_ms));
    if file.previews.len() >= MAX_PREVIEWS {
        return Err(WorkEngineError::Invalid(
            "Too many pending sample previews; retry after they expire.".into(),
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    if file.previews.iter().any(|item| item.id == id)
        || file.completed_previews.iter().any(|item| item.id == id)
    {
        return Err(WorkEngineError::State(
            "A preview identity is already in use; preview again.".into(),
        ));
    }
    file.previews.push(PreviewReceipt {
        draft_digest: digest(&id, uid, owner_epoch, draft),
        id: id.clone(),
        work_uid: uid.as_str().to_owned(),
        owner_epoch,
        work_revision,
        source_run_digest: source_run_digest.map(str::to_owned),
        created_at_ms: now_ms,
    });
    persist_samples_file(root, session, &file)?;
    Ok(id)
}

pub(in crate::work_engine::rework_handoff) struct SampleSaveContext<'a> {
    pub(in crate::work_engine::rework_handoff) uid: &'a WorkUid,
    pub(in crate::work_engine::rework_handoff) owner_epoch: u64,
    pub(in crate::work_engine::rework_handoff) work_revision: u64,
    pub(in crate::work_engine::rework_handoff) source_run_digest: Option<String>,
    pub(in crate::work_engine::rework_handoff) now_ms: u64,
}

fn saved_preview(
    file: &CheckSampleFile,
    uid: &WorkUid,
    owner_epoch: u64,
    draft: &CheckSampleDraft,
    preview_id: &str,
    expected_digest: &str,
    source_run_digest: Option<&str>,
) -> Result<Option<CheckSample>, WorkEngineError> {
    let completed: Vec<_> = file
        .completed_previews
        .iter()
        .filter(|item| item.id == preview_id)
        .collect();
    if completed.is_empty() {
        return Ok(None);
    }
    if completed.len() != 1
        || completed[0].work_uid != uid.as_str()
        || completed[0].owner_epoch != owner_epoch
        || completed[0].source_run_digest.as_deref() != source_run_digest
        || completed[0].draft_digest != expected_digest
    {
        return Err(WorkEngineError::Refused(
            "The saved preview does not match this Work and draft.".into(),
        ));
    }
    let sample = file
        .samples
        .iter()
        .find(|sample| sample.id == completed[0].sample_id && sample.work_uid == uid.as_str())
        .cloned()
        .ok_or_else(|| WorkEngineError::State("The saved sample is unavailable.".into()))?;
    if sample.name != draft.name
        || sample.columns != draft.columns
        || sample.expected_order != draft.expected_order
        || sample.fictional_data != draft.fictional_data
        || sample.source_run_id != draft.source_run_id
        || sample.source_delivery_version != draft.source_delivery_version
        || sample.work_revision_at_save != Some(completed[0].work_revision)
        || sample.source_run_result_digest_at_save.as_deref() != source_run_digest
    {
        return Err(WorkEngineError::State(
            "The saved sample no longer matches its preview.".into(),
        ));
    }
    Ok(Some(sample))
}

pub(in crate::work_engine::rework_handoff) fn save_check_sample_file(
    root: &Path,
    session: &str,
    context: SampleSaveContext<'_>,
    request: CheckSampleSaveRequest,
) -> Result<CheckSample, WorkEngineError> {
    let SampleSaveContext {
        uid,
        owner_epoch,
        work_revision,
        source_run_digest,
        now_ms,
    } = context;
    let CheckSampleSaveRequest {
        sample: draft,
        preview_id,
        consent,
    } = request;
    if !consent {
        return Err(WorkEngineError::Refused(
            "Saving a local check sample requires explicit consent after preview.".into(),
        ));
    }
    let parsed = uuid::Uuid::parse_str(&preview_id)
        .map_err(|_| WorkEngineError::Refused("Preview this sample before saving it.".into()))?;
    if parsed.to_string() != preview_id {
        return Err(WorkEngineError::Refused(
            "Preview this sample before saving it.".into(),
        ));
    }
    let draft = normalize_draft(draft);
    validate_draft(&draft)?;
    validate_source_binding(&draft, source_run_digest.as_deref())?;
    let path = samples_path(root, session);
    let _lock = try_sample_lock(&path)?;
    let mut file = load_samples_file(root, session)?;
    let expected_digest = digest(&preview_id, uid, owner_epoch, &draft);
    if let Some(sample) = saved_preview(
        &file,
        uid,
        owner_epoch,
        &draft,
        &preview_id,
        &expected_digest,
        source_run_digest.as_deref(),
    )? {
        // A prior rename may have succeeded while directory sync failed.
        persist_samples_file(root, session, &file)?;
        return Ok(sample);
    }
    let matching: Vec<_> = file
        .previews
        .iter()
        .enumerate()
        .filter(|(_, item)| item.id == preview_id)
        .collect();
    if matching.len() != 1 {
        return Err(WorkEngineError::Refused(
            "Preview this sample before saving it.".into(),
        ));
    }
    let (index, receipt) = matching[0];
    if receipt.work_uid != uid.as_str()
        || receipt.owner_epoch != owner_epoch
        || receipt.work_revision != work_revision
        || receipt.source_run_digest.as_deref() != source_run_digest.as_deref()
        || receipt.draft_digest != expected_digest
        || !current(receipt.created_at_ms, now_ms)
    {
        return Err(WorkEngineError::Refused(
            "The preview is expired or does not match this Work and draft; preview again.".into(),
        ));
    }
    if file.samples.len() >= MAX_SAMPLES {
        return Err(WorkEngineError::Invalid(format!(
            "At most {MAX_SAMPLES} local check samples are kept."
        )));
    }
    let sample = CheckSample {
        id: uuid::Uuid::new_v4().to_string(),
        work_uid: uid.as_str().to_owned(),
        name: draft.name,
        columns: draft.columns,
        expected_order: draft.expected_order,
        fictional_data: draft.fictional_data,
        source_run_id: draft.source_run_id,
        source_delivery_version: draft.source_delivery_version,
        source_run_known_at_save: source_run_digest.is_some(),
        work_revision_at_save: Some(work_revision),
        source_run_result_digest_at_save: source_run_digest,
        source_version_verified: false,
        shared_within_session: true,
        local_only: true,
        created_at_ms: now_ms,
    };
    file.previews.remove(index);
    file.completed_previews.push(CompletedPreview {
        id: preview_id,
        work_uid: uid.as_str().to_owned(),
        owner_epoch,
        work_revision,
        source_run_digest: sample.source_run_result_digest_at_save.clone(),
        draft_digest: expected_digest,
        sample_id: sample.id.clone(),
    });
    file.samples.push(sample.clone());
    persist_samples_file(root, session, &file)?;
    Ok(sample)
}
