use super::*;
use std::{io, path::Path, time::Duration};

const MAX_BYTES: u64 = 4 * 1024 * 1024;

impl WorkEngine {
    /// Read a persisted view revision for this conversation's local Work.
    pub async fn annotated_history(
        &self,
        uid: &WorkUid,
        revision: Option<usize>,
    ) -> Result<WorkHistory, WorkEngineError> {
        let header = self.history_header(uid).await?;
        let overlay = load_overlay(self.ledger()?.root(), &self.session().session_id(), uid)?;
        project(
            &header,
            &overlay,
            revision,
            self.session().artifact_store().as_deref(),
        )
    }

    /// Save one new annotation revision. Execution and acceptance records are untouched.
    pub async fn annotate_history(
        &self,
        uid: &WorkUid,
        expected: usize,
        note: HistoryNote,
    ) -> Result<usize, WorkEngineError> {
        let header = self.history_header(uid).await?;
        if evidence(&header, &note.location).is_none() {
            return Err(WorkEngineError::NotFound(
                "Unknown or foreign Run receipt.".into(),
            ));
        }
        if note.goals.iter().any(|id| {
            !header
                .control
                .steps
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|step| &step.node_id == id)
        }) {
            return Err(WorkEngineError::Invalid(
                "Unknown goal in this Work plan.".into(),
            ));
        }
        persist(
            self.ledger()?.root(),
            &self.session().session_id(),
            uid,
            expected,
            note,
        )
    }
}

fn path(root: &Path, session: &str, uid: &WorkUid) -> std::path::PathBuf {
    let key = crate::subagent::result::sha256_json(&serde_json::json!([session, uid.as_str()]));
    root.join(format!("history-view-{key}.json"))
}

fn load_overlay(
    root: &Path,
    session: &str,
    uid: &WorkUid,
) -> Result<HistoryOverlay, WorkEngineError> {
    let path = path(root, session, uid);
    match super::super::storage::read_text(&path, MAX_BYTES) {
        Ok(data) => serde_json::from_str(&data)
            .map_err(|_| WorkEngineError::State("The history annotation file is invalid.".into())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(HistoryOverlay::default()),
        Err(error) => Err(error.into()),
    }
}

fn persist(
    root: &Path,
    session: &str,
    uid: &WorkUid,
    expected: usize,
    note: HistoryNote,
) -> Result<usize, WorkEngineError> {
    let path = path(root, session, uid);
    let _lock = kiana_core::file_lock::FileLock::acquire_with_timeout(
        path.with_extension("lock"),
        Duration::from_secs(2),
    )?;
    let mut overlay = load_overlay(root, session, uid)?;
    if overlay.revisions.len() != expected {
        return Err(WorkEngineError::State(
            "History annotations changed. Read the latest view before editing.".into(),
        ));
    }
    let mut notes = overlay.notes(None)?.to_vec();
    notes.retain(|existing| existing.location != note.location);
    if !note.goals.is_empty() || !note.explanation.is_empty() {
        notes.push(note);
    }
    let revision = overlay.revise(notes)?;
    let value = serde_json::to_value(&overlay).map_err(io::Error::other)?;
    let encoded = kiana_json::stringify_native(&value);
    if encoded.len() as u64 > MAX_BYTES {
        return Err(WorkEngineError::Invalid(
            "History annotations exceed their storage budget.".into(),
        ));
    }
    kiana_config::atomic_file::write_atomic(
        &path,
        encoded.as_bytes(),
        kiana_config::atomic_file::AtomicWriteMode::Private,
    )?;
    Ok(revision)
}

#[cfg(test)]
mod tests;
