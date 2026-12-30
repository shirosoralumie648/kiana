//! Work records and control history projected for the current session.

use std::path::Path;

use crate::subagent::work_store::{DurableWorkStore, WorkHeader, WorkRecord};
use crate::work_d0::control::{WorkAcceptanceProof, WorkControl, WorkControlChange};
use crate::work_d0::ledger::{
    DurableWorkLedgerV3, LedgerChange, LedgerEvent, LedgerSnapshot, WorkLedgerV3,
};
use crate::work_d0::types::JournalSeq;
use crate::work_d0::{CommitError, WorkUid};

use super::{WorkEngine, WorkEngineError};

/// Matching context for previously reviewed test checks of one Work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WorkCheckContext {
    pub workdir: Option<String>,
    pub workspace_revision: Option<String>,
}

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

    /// Frozen acceptance criteria that belong to this Work.
    pub(crate) fn check_acceptance_criteria(&self) -> Vec<String> {
        if let Some(criteria) = self
            .legacy
            .as_ref()
            .map(|work| &work.acceptance_criteria)
            .filter(|criteria| !criteria.is_empty())
        {
            return criteria.clone();
        }
        self.current
            .as_ref()
            .map(|work| &work.control)
            .or_else(|| self.legacy.as_ref().map(|work| &work.control))
            .map(contract_criteria)
            .unwrap_or_default()
    }

    /// Logical working directory of the verified Run, never an isolation path.
    pub(crate) fn check_workdir(&self) -> Option<String> {
        let header = self.legacy.as_ref()?;
        let run = proof_run(header, self.check_proof())?;
        let workdir = run.request.workdir.as_deref()?.trim();
        (!workdir.is_empty()).then(|| crate::receipt::canonical_workdir(Path::new(workdir)))
    }

    /// Workspace fingerprint observed when this Work was verified.
    pub(crate) fn check_workspace_revision(&self) -> Option<String> {
        let current = self
            .current
            .as_ref()
            .and_then(|work| work.control.acceptance.proof.as_ref());
        let legacy = self
            .legacy
            .as_ref()
            .and_then(|work| work.control.acceptance.proof.as_ref());
        if let Some(revision) = current
            .and_then(|proof| proof.workspace_revision.as_deref())
            .map(str::trim)
            .filter(|revision| !revision.is_empty())
        {
            return Some(revision.to_owned());
        }
        if let Some(revision) = legacy
            .and_then(|proof| proof.workspace_revision.as_deref())
            .map(str::trim)
            .filter(|revision| !revision.is_empty())
        {
            return Some(revision.to_owned());
        }
        let header = self.legacy.as_ref()?;
        let run = proof_run(header, legacy.or(current))?;
        run.terminal_result()?
            .receipt_scopes
            .iter()
            .rev()
            .find_map(|scope| {
                scope
                    .context
                    .workspace_revision
                    .as_deref()
                    .map(str::trim)
                    .filter(|revision| !revision.is_empty())
                    .map(str::to_owned)
            })
    }

    pub(crate) fn check_context(&self) -> WorkCheckContext {
        WorkCheckContext {
            workdir: self.check_workdir(),
            workspace_revision: self.check_workspace_revision(),
        }
    }

    fn check_proof(&self) -> Option<&WorkAcceptanceProof> {
        self.current
            .as_ref()
            .and_then(|work| work.control.acceptance.proof.as_ref())
            .or_else(|| {
                self.legacy
                    .as_ref()
                    .and_then(|work| work.control.acceptance.proof.as_ref())
            })
    }
}

fn proof_run<'a>(
    header: &'a WorkHeader,
    proof: Option<&WorkAcceptanceProof>,
) -> Option<&'a WorkRecord> {
    match proof.and_then(|proof| proof.run_id.as_deref()) {
        Some(run_id) => header.runs.get(run_id),
        None => header.tip_run(),
    }
}

fn contract_criteria(control: &WorkControl) -> Vec<String> {
    let Some(goal) = control.goal_contract.as_ref() else {
        return Vec::new();
    };
    let mut clauses: Vec<_> = goal
        .clauses()
        .values()
        .filter(|clause| clause.id.as_str().starts_with("criterion-"))
        .collect();
    clauses.sort_by_key(|clause| {
        clause
            .id
            .as_str()
            .strip_prefix("criterion-")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(u64::MAX)
    });
    clauses
        .into_iter()
        .map(|clause| clause.text.clone())
        .collect()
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
    let legacy = Box::pin(store.legacy_headers(session_id)).await?;
    let ledger = DurableWorkLedgerV3::new(store.root(), session_id);
    let snapshot = Box::pin(ledger.snapshot()).await?;
    project_records(session_id, legacy, snapshot)
}

// Keep the by-value header and ledger-state projection out of the reader's
// poll frame while either of the storage futures is running.
fn project_records(
    session_id: &str,
    legacy: Option<Vec<WorkHeader>>,
    snapshot: Option<LedgerSnapshot>,
) -> Result<Vec<WorkEngineRecord>, WorkEngineError> {
    let Some(snapshot) = snapshot else {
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
