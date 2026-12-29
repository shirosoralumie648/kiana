//! Run a local sample operation while the Work ownership transaction is held.

use std::any::Any;
use std::io;
use std::sync::Mutex;

use async_trait::async_trait;
use kiana_core::storage::{BoxError, SessionChange, Tx};

use crate::subagent::work_store::{DurableWorkStore, WorkHeader, work_target};
use crate::work_d0::WorkUid;
use crate::work_d0::ledger::{LedgerSnapshot, ledger_target};
use crate::work_d0::session_documents::DurableSessionDocuments;

use super::super::{WorkEngine, WorkEngineError};

type Action<'a> = Box<dyn FnOnce() -> Box<dyn Any + Send> + Send + 'a>;

struct OwnerGuard<'a> {
    session: String,
    uid: WorkUid,
    revision: u64,
    owner_epoch: u64,
    expected_legacy: WorkHeader,
    current: bool,
    action: Mutex<Option<Action<'a>>>,
}

fn refusal(message: &'static str) -> BoxError {
    Box::new(io::Error::other(message))
}

#[async_trait]
impl SessionChange for OwnerGuard<'_> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let legacy = if self.current {
            let value = tx.doc(&ledger_target()).await?.value();
            let snapshot =
                LedgerSnapshot::decode(value).map_err(|error| Box::new(error) as BoxError)?;
            let state = snapshot
                .works
                .get(&self.uid)
                .ok_or_else(|| refusal("Work is unavailable."))?;
            if state.owner.0 != self.session || state.detached || state.revision.0 != self.revision
            {
                return Err(refusal(
                    "Work ownership or revision changed; review and retry.",
                ));
            }
            if let Some(archive) = snapshot.archived_legacy() {
                serde_json::from_str(archive).map_err(|_| refusal("Work history is invalid."))?
            } else {
                tx.doc(&work_target()).await?.value()
            }
        } else {
            tx.doc(&work_target()).await?.value()
        };
        let headers = DurableWorkStore::project_headers(&self.session, &legacy)
            .map_err(|error| Box::new(error) as BoxError)?;
        let mut matches = headers
            .iter()
            .filter(|header| header.work_uid == self.uid.as_str());
        let header = matches
            .next()
            .ok_or_else(|| refusal("Work history is unavailable."))?;
        if matches.next().is_some() {
            return Err(refusal("Work identity is ambiguous."));
        }
        if header != &self.expected_legacy
            || header.owner_epoch != self.owner_epoch
            || (!self.current
                && (!header.is_writable_by(&self.session) || header.revision != self.revision))
        {
            return Err(refusal(
                "Work ownership or revision changed; review and retry.",
            ));
        }
        // Lock order is Work session transaction, then the sample-file lock.
        // The action is synchronous and must never re-enter the Work store.
        let action = self
            .action
            .lock()
            .map_err(|_| refusal("Sample operation lock failed."))?
            .take()
            .ok_or_else(|| refusal("Sample operation was already consumed."))?;
        Ok(action())
    }
}

pub(super) async fn with_owner<T, F>(
    engine: &WorkEngine,
    uid: &WorkUid,
    action: F,
) -> Result<T, WorkEngineError>
where
    T: Send + 'static,
    F: FnOnce(WorkHeader, String, std::path::PathBuf) -> Result<T, WorkEngineError> + Send,
{
    if !engine.session().has_local_work_history() {
        return Err(WorkEngineError::Refused(
            "Work history requires a local conversation.".into(),
        ));
    }
    let session = engine.session().session_id();
    let record = engine.status_uid(uid).await?;
    if !record.is_writable_by(&session) {
        return Err(WorkEngineError::Refused(
            "Work history is outside this conversation's ownership.".into(),
        ));
    }
    let expected_legacy = record.legacy.clone().ok_or_else(|| {
        WorkEngineError::NotFound("Work has no retained per-Run receipt history.".into())
    })?;
    let header = record.projected_header().ok_or_else(|| {
        WorkEngineError::NotFound("Work has no retained per-Run receipt history.".into())
    })?;
    let root = engine.ledger()?.root().to_path_buf();
    let action_session = session.clone();
    let action_root = root.clone();
    let guard = OwnerGuard {
        session: session.clone(),
        uid: uid.clone(),
        revision: header.revision,
        owner_epoch: header.owner_epoch,
        expected_legacy,
        current: record.current.is_some(),
        action: Mutex::new(Some(Box::new(move || {
            Box::new(action(header, action_session, action_root))
        }))),
    };
    let documents = DurableSessionDocuments::new(root, session);
    let output = documents
        .commit(&guard)
        .await
        .map_err(WorkEngineError::State)?;
    *output
        .downcast::<Result<T, WorkEngineError>>()
        .map_err(|_| WorkEngineError::State("Unexpected sample operation result.".into()))?
}

#[cfg(test)]
#[path = "owner_guard/tests.rs"]
mod tests;
