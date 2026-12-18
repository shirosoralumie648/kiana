//! Work records and control history projected for the current session.

use crate::subagent::work_store::{DurableWorkStore, WorkHeader};
use crate::work_d0::control::WorkControlChange;
use crate::work_d0::ledger::{DurableWorkLedgerV3, LedgerChange, LedgerEvent, WorkLedgerV3};
use crate::work_d0::types::JournalSeq;
use crate::work_d0::{CommitError, WorkUid};

use super::{WorkEngine, WorkEngineError};

/// A Work and any compatible legacy data retained after ledger adoption.
/// When present, `current` is authoritative for ownership, revision and lifecycle.
#[derive(Debug, Clone)]
pub struct WorkEngineRecord {
    pub uid: WorkUid,
    pub current: Option<WorkLedgerV3>,
    pub legacy: Option<WorkHeader>,
}

impl WorkEngineRecord {
    /// Preserve archived runs while projecting controls and ownership from the current ledger.
    pub(crate) fn projected_header(&self) -> Option<WorkHeader> {
        let mut header = self.legacy.clone()?;
        if let Some(current) = &self.current {
            header.control.clone_from(&current.control);
            header.revision = current.revision.0;
            header.detached = current.detached;
            header.owner_conversation_id.clone_from(&current.owner.0);
            header.state =
                crate::subagent::work_store::WorkLifecycle::parse(current.lifecycle.as_str())?;
            header.active_run_id.clone_from(&current.active_run);
            if let Some(objective) = &current.control.objective {
                header.objective.clone_from(objective);
            }
        }
        Some(header)
    }

    /// Resolve both ledger formats through the same authoritative projection.
    /// Use a private copy of the store when the original must remain read-only.
    pub async fn read_all(
        store: &DurableWorkStore,
        session_id: &str,
    ) -> Result<Vec<Self>, WorkEngineError> {
        read_records(store, session_id).await
    }

    /// Checks whether this resolved Work record can be changed from the session.
    pub fn is_writable_by(&self, session_id: &str) -> bool {
        if let Some(current) = &self.current {
            return current.owner.0 == session_id && !current.detached;
        }
        self.legacy
            .as_ref()
            .is_some_and(|legacy| legacy.is_writable_by(session_id))
    }
}

impl WorkEngine {
    /// Reads committed control changes up to the journal cursor of a projected Work record.
    pub async fn control_history(
        &self,
        uid: &WorkUid,
        through: JournalSeq,
    ) -> Result<Vec<WorkControlChange>, WorkEngineError> {
        let store = self.ledger()?;
        let ledger = DurableWorkLedgerV3::new(store.root(), self.session.session_id());
        let Some(snapshot) = ledger.snapshot().await? else {
            return Ok(Vec::new());
        };
        Ok(snapshot
            .journal
            .into_iter()
            .take_while(|entry| entry.journal_seq <= through)
            .filter_map(|entry| match entry.event {
                LedgerEvent::Change {
                    change: LedgerChange::ApplyControl { request, change },
                } if &request.work_uid == uid => Some(*change),
                _ => None,
            })
            .collect())
    }

    /// Lists the project Work records visible to the current session.
    pub async fn list_records(&self) -> Result<Vec<WorkEngineRecord>, WorkEngineError> {
        read_records(self.ledger()?.as_ref(), &self.session.session_id()).await
    }

    /// Loads the visible Work record for a stable Work identifier.
    pub async fn status_uid(&self, uid: &WorkUid) -> Result<WorkEngineRecord, WorkEngineError> {
        self.list_records()
            .await?
            .into_iter()
            .find(|record| &record.uid == uid)
            .ok_or_else(|| {
                WorkEngineError::NotFound(format!("Work {uid} was not found in this session."))
            })
    }
    pub(crate) async fn status_id(
        &self,
        id: crate::subagent::WorkId,
    ) -> Result<WorkEngineRecord, WorkEngineError> {
        self.list_records()
            .await?
            .into_iter()
            .find(|record| {
                record
                    .legacy
                    .as_ref()
                    .is_some_and(|work| work.work_id == id)
            })
            .ok_or(WorkEngineError::WorkNotFound(id))
    }
}

pub(crate) async fn read_records(
    store: &DurableWorkStore,
    session_id: &str,
) -> Result<Vec<WorkEngineRecord>, WorkEngineError> {
    // Read the legacy side first. A concurrent adoption can only advance this
    // read to v3, whose archive is from the same transaction as the cutover.
    let legacy = store.legacy_headers(session_id).await?;
    let ledger = DurableWorkLedgerV3::new(store.root(), session_id);
    let Some(snapshot) = ledger.snapshot().await? else {
        let legacy =
            legacy.ok_or_else(|| CommitError::Storage("Work cutover has no v3 ledger".into()))?;
        return Ok(legacy
            .into_iter()
            .map(|header| WorkEngineRecord {
                uid: WorkUid(header.work_uid.clone()),
                current: None,
                legacy: Some(header),
            })
            .collect());
    };
    let legacy = match snapshot.archived_legacy() {
        Some(archive) => {
            let value = serde_json::from_str(archive)
                .map_err(|error| CommitError::Storage(error.to_string()))?;
            DurableWorkStore::project_headers(session_id, &value)?
        }
        None => legacy.unwrap_or_default(),
    };
    let mut current = snapshot.works;
    let mut records = Vec::with_capacity(current.len() + legacy.len());
    for header in legacy {
        let uid = WorkUid(header.work_uid.clone());
        let state = current.remove(&uid);
        records.push(WorkEngineRecord {
            uid,
            current: state,
            legacy: Some(header),
        });
    }
    records.extend(current.into_iter().map(|(uid, state)| WorkEngineRecord {
        uid,
        current: Some(state),
        legacy: None,
    }));
    Ok(records)
}
