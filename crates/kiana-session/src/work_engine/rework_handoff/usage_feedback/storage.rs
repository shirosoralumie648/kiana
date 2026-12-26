//! 实际使用反馈的本地文件读写。

use std::io;
use std::path::{Path, PathBuf};

use crate::work_d0::WorkUid;
use crate::work_engine::WorkEngineError;

use super::{FEEDBACK_VERSION, MAX_FEEDBACK_BYTES, UsageFeedbackFile};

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
            let file: UsageFeedbackFile = serde_json::from_str(&data).map_err(|_| {
                WorkEngineError::State("The usage feedback file is invalid.".into())
            })?;
            if file.version != FEEDBACK_VERSION {
                return Err(WorkEngineError::State(
                    "The usage feedback file version is unsupported.".into(),
                ));
            }
            Ok(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(UsageFeedbackFile::default()),
        Err(error) => Err(error.into()),
    }
}

pub(in crate::work_engine::rework_handoff) fn persist_feedback_file(
    root: &Path,
    session: &str,
    uid: &WorkUid,
    file: &UsageFeedbackFile,
) -> Result<(), WorkEngineError> {
    let path = feedback_path(root, session, uid);
    let value = serde_json::to_value(file).map_err(io::Error::other)?;
    let encoded = kiana_json::stringify_native(&value);
    if encoded.len() as u64 > MAX_FEEDBACK_BYTES {
        return Err(WorkEngineError::Invalid(
            "Usage feedback exceeds its storage budget.".into(),
        ));
    }
    kiana_config::atomic_file::write_atomic(
        &path,
        encoded.as_bytes(),
        kiana_config::atomic_file::AtomicWriteMode::Private,
    )?;
    Ok(())
}
