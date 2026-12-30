//! Transactional, session-scoped storage for Work event inboxes.
use std::any::Any;
use std::io;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use kiana_core::storage::{
    BoxError, DocDefinition, DocTarget, DocToken, DocumentSemantics, JsonObject, SessionChange, Tx,
    define_doc,
};
use serde_json::{Map, Value};

use crate::durable_store::DurableSessionStore;
use crate::subagent::work_store::{DurableWorkStore, WorkLifecycle, work_target};
use crate::work_d0::WorkUid;
use crate::work_d0::ledger::{LedgerSnapshot, WorkLifecycleV3, ledger_target};

use super::{WorkEngine, WorkEngineError};

const MAX_BYTES: usize = 8 * 1024 * 1024;
static INBOX: LazyLock<DocToken> = LazyLock::new(|| {
    define_doc(DocDefinition::new(
        "kiana.work_event_inboxes",
        1,
        DocumentSemantics::SESSION,
    ))
});
fn target() -> DocTarget {
    DocTarget::session(&INBOX)
}
fn fail(message: impl Into<String>) -> BoxError {
    Box::new(io::Error::other(message.into()))
}

type Action<'a, T> = Box<dyn FnOnce(Option<Value>, &str) -> Result<(Value, T), String> + Send + 'a>;
struct InboxChange<'a, T> {
    owner: &'a str,
    uid: &'a WorkUid,
    write: bool,
    action: Mutex<Option<Action<'a, T>>>,
}

#[async_trait]
impl<T: Send + 'static> SessionChange for InboxChange<'_, T> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let authority = authority(tx, self.owner, self.uid).await?;
        let generation = authority.current;
        let existing = tx.snapshot(&target()).await?;
        let mut doc = match existing {
            Some(doc) => doc,
            None => JsonObject::from_iter([
                ("version".into(), Value::from(1)),
                ("works".into(), Value::Object(Map::new())),
            ]),
        };
        if kiana_json::stringify(&Value::Object(doc.clone().into_iter().collect())).len()
            > MAX_BYTES
        {
            return Err(fail("event inbox session capacity exceeded"));
        }
        if doc.len() != 2 || doc.get("version").and_then(Value::as_u64) != Some(1) {
            return Err(fail("unsupported or corrupt event inbox document"));
        }
        let works = doc
            .get_mut("works")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| fail("corrupt event inbox map"))?;
        let previous = match works.get(self.uid.as_str()) {
            Some(Value::Object(entry)) if entry.len() == 2 => {
                let stored = entry
                    .get("generation")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail("event inbox generation missing"))?;
                if stored != generation && Some(stored) != authority.legacy.as_deref() {
                    return Err(fail(
                        "event inbox ownership changed; previous authorization is invalid",
                    ));
                }
                Some(
                    entry
                        .get("payload")
                        .cloned()
                        .ok_or_else(|| fail("event inbox payload missing"))?,
                )
            }
            Some(_) => return Err(fail("corrupt event inbox entry")),
            None => None,
        };
        let action = self
            .action
            .lock()
            .map_err(|_| fail("event inbox action lock poisoned"))?
            .take()
            .ok_or_else(|| fail("event inbox action already used"))?;
        let (payload, result) = action(previous, &generation).map_err(fail)?;
        if self.write {
            works.insert(
                self.uid.as_str().to_owned(),
                Value::Object(Map::from_iter([
                    ("generation".into(), Value::String(generation)),
                    ("payload".into(), payload),
                ])),
            );
            if kiana_json::stringify(&Value::Object(doc.clone().into_iter().collect())).len()
                > MAX_BYTES
            {
                return Err(fail("event inbox session capacity exceeded"));
            }
            *tx.doc(&target()).await?.value_mut() = doc;
        }
        Ok(Box::new(result))
    }
}

struct Authority {
    current: String,
    legacy: Option<String>,
}

async fn authority(tx: &dyn Tx, owner: &str, uid: &WorkUid) -> Result<Authority, BoxError> {
    if let Some(value) = tx.snapshot(&ledger_target()).await? {
        let snapshot = LedgerSnapshot::decode(value).map_err(|error| fail(error.to_string()))?;
        let state = snapshot
            .works
            .get(uid)
            .ok_or_else(|| fail("Work is not present in the current ledger"))?;
        if state.owner.0 != owner
            || state.detached
            || matches!(
                state.lifecycle,
                WorkLifecycleV3::Closed | WorkLifecycleV3::Archived
            )
        {
            return Err(fail("Work is not writable and open in this session"));
        }
        let mut previous: Option<(&str, bool)> = None;
        let mut generation = None;
        for entry in &snapshot.journal {
            for current in entry.states.iter().filter(|state| &state.work_uid == uid) {
                let identity = (current.owner.0.as_str(), current.detached);
                if previous != Some(identity) {
                    generation = Some(entry.journal_seq.0);
                }
                previous = Some(identity);
            }
        }
        let seq = generation.ok_or_else(|| fail("Work ownership history missing"))?;
        let legacy = if seq == 1 {
            match snapshot.archived_legacy() {
                Some(archive) => {
                    let value = kiana_json::js_parse::parse(archive)
                        .map_err(|error| fail(error.to_string()))?;
                    let object = value
                        .as_object()
                        .ok_or_else(|| fail("invalid legacy archive"))?;
                    legacy_generation(&object.clone().into_iter().collect(), owner, uid).ok()
                }
                None => None,
            }
        } else {
            None
        };
        return Ok(Authority {
            current: format!("v3:{seq}"),
            legacy,
        });
    }
    let legacy = tx
        .snapshot(&work_target())
        .await?
        .ok_or_else(|| fail("Work ledger missing"))?;
    Ok(Authority {
        current: legacy_generation(&legacy, owner, uid)?,
        legacy: None,
    })
}

fn legacy_generation(legacy: &JsonObject, owner: &str, uid: &WorkUid) -> Result<String, BoxError> {
    let version = legacy
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| fail("invalid legacy Work version"))?;
    if !matches!(version, 1 | 2) {
        return Err(fail("unsupported legacy Work version"));
    }
    if legacy.get("works").is_some_and(|works| !works.is_object()) {
        return Err(fail("invalid legacy Work headers"));
    }
    let headers = DurableWorkStore::project_headers(owner, legacy)
        .map_err(|error| fail(error.to_string()))?;
    let mut matches = headers
        .iter()
        .filter(|header| header.work_uid == uid.as_str());
    let header = matches.next().ok_or_else(|| fail("Work unavailable"))?;
    if matches.next().is_some()
        || !header.is_writable_by(owner)
        || matches!(
            header.state,
            WorkLifecycle::Closed | WorkLifecycle::Archived
        )
    {
        return Err(fail(
            "Work is not uniquely writable and open in this session",
        ));
    }
    Ok(format!("legacy:{}", header.owner_epoch))
}

impl WorkEngine {
    pub(super) async fn event_transaction<'a, T, F>(
        &'a self,
        uid: &'a WorkUid,
        owner: &'a str,
        write: bool,
        action: F,
    ) -> Result<T, WorkEngineError>
    where
        T: Send + 'static,
        F: FnOnce(Option<Value>, &str) -> Result<(Value, T), String> + Send + 'a,
    {
        self.ensure_execution()?;
        if !self.session.has_local_work_history() {
            return Err(WorkEngineError::Refused(
                "Work history requires a local conversation.".into(),
            ));
        }
        if self.session.session_id() != owner {
            return Err(WorkEngineError::Refused("The session changed.".into()));
        }
        let ledger = self.ledger()?;
        let store = DurableSessionStore::new(ledger.root());
        // The configured Work root is a trusted local directory. Refuse an
        // already-linked session path; the durable backend still opens by path,
        // so this is not protection against a hostile concurrent path replacement.
        #[cfg(any(unix, windows))]
        let _checked_directory = {
            let path = store.session_path(owner);
            let name = path
                .file_name()
                .ok_or_else(|| WorkEngineError::State("Invalid Work session path.".into()))?;
            let root = crate::confined_fs::WorkspaceRoot::open(ledger.root())
                .map_err(|error| WorkEngineError::State(error.to_string()))?;
            root.open_directory(std::path::Path::new(name))
                .map_err(|error| WorkEngineError::State(error.to_string()))?
        };
        #[cfg(not(any(unix, windows)))]
        return Err(WorkEngineError::Refused(
            "Event storage is unavailable on this platform.".into(),
        ));
        let change = InboxChange {
            owner,
            uid,
            write,
            action: Mutex::new(Some(Box::new(action))),
        };
        let result = store
            .commit(owner, &change)
            .await
            .map_err(WorkEngineError::State)?;
        result
            .downcast::<T>()
            .map(|result| *result)
            .map_err(|_| WorkEngineError::State("Unexpected event transaction result.".into()))
    }
}

#[cfg(test)]
mod tests;
