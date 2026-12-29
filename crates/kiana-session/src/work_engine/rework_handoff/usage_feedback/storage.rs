//! 实际使用反馈的本地文件读写。

use std::io;
use std::path::{Path, PathBuf};

use crate::work_d0::WorkUid;
use crate::work_engine::WorkEngineError;

use super::{
    FEEDBACK_VERSION, FeedbackHandling, LEGACY_FEEDBACK_VERSION, MAX_FEEDBACK_BYTES, OutcomeStatus,
    UsageFeedbackFile,
};

pub(in crate::work_engine::rework_handoff) fn feedback_path(
    root: &Path,
    session: &str,
    uid: &WorkUid,
) -> PathBuf {
    let key = crate::subagent::result::sha256_json(&serde_json::json!([session, uid.as_str()]));
    root.join(format!("rework-feedback-{key}.json"))
}

pub(in crate::work_engine::rework_handoff) fn load_feedback_file(
    root: &Path,
    session: &str,
    uid: &WorkUid,
) -> Result<UsageFeedbackFile, WorkEngineError> {
    let path = feedback_path(root, session, uid);
    match crate::work_engine::storage::read_text(&path, MAX_FEEDBACK_BYTES) {
        Ok(data) => {
            let mut file: UsageFeedbackFile = serde_json::from_str(&data).map_err(|_| {
                WorkEngineError::State("The usage feedback file is invalid.".into())
            })?;
            match file.version {
                LEGACY_FEEDBACK_VERSION => file.version = FEEDBACK_VERSION,
                FEEDBACK_VERSION => {}
                _ => {
                    return Err(WorkEngineError::State(
                        "The usage feedback file version is unsupported.".into(),
                    ));
                }
            }
            if file.feedback.iter().any(|record| {
                record.work_uid != uid.as_str()
                    || (record.outcome.status == OutcomeStatus::ReworkPending)
                        != record.pending_rework.is_some()
                    || record.pending_rework.as_ref().is_some_and(|pending| {
                        pending.command_id != format!("usage-feedback:{}", record.id)
                            || record.handling != FeedbackHandling::RequestRework
                            || record.outcome.rework_reason.is_none()
                    })
            }) {
                return Err(WorkEngineError::State(
                    "The usage feedback file has inconsistent Work or rework identity.".into(),
                ));
            }
            Ok(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(UsageFeedbackFile::default()),
        Err(error) => Err(error.into()),
    }
}

pub(in crate::work_engine::rework_handoff) fn encode_feedback_file(
    file: &UsageFeedbackFile,
) -> Result<String, WorkEngineError> {
    let value = serde_json::to_value(file).map_err(io::Error::other)?;
    let encoded = kiana_json::stringify_native(&value);
    if encoded.len() as u64 > MAX_FEEDBACK_BYTES {
        return Err(WorkEngineError::Invalid(
            "Usage feedback exceeds its storage budget.".into(),
        ));
    }
    Ok(encoded)
}

pub(in crate::work_engine::rework_handoff) fn persist_feedback_file(
    root: &Path,
    session: &str,
    uid: &WorkUid,
    file: &UsageFeedbackFile,
) -> Result<(), WorkEngineError> {
    let path = feedback_path(root, session, uid);
    let encoded = encode_feedback_file(file)?;
    kiana_config::atomic_file::write_atomic(
        &path,
        encoded.as_bytes(),
        kiana_config::atomic_file::AtomicWriteMode::Private,
    )?;
    Ok(())
}
