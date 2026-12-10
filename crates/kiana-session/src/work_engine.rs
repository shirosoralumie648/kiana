//! Session entry point for Work, delegated roles, fleets, and workflow runs.

mod charters;
pub(crate) mod control;
mod memory;
mod read_projection;
pub(crate) mod records;
pub(crate) mod storage;
mod verification;
mod workflows;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use kiana_resources::system_prompt::PromptMode;
use serde_json::json;

use crate::AgentSession;
use crate::fleet::registry::{RoleEntry, RoleRegistry};
use crate::fleet::{AgentId, Fleet, FleetAuthority, FleetError, SpawnRequest, WeakFleet};
use crate::subagent::result::sha256_hex;
use crate::subagent::work_store::{DurableWorkStore, WorkHeader};
use crate::subagent::{WorkAcceptanceDecision, WorkId, WorkRecord, WorkStoreError};
use crate::work_context::{
    ACTIVE_WORK_CUSTOM_TYPE, active_work_uid_from_entries, focus_marker_data,
};
use crate::work_d0::{CommitError, WorkUid};
use crate::work_pm_v2::{WorkProjectError, host_authority::session_authority};
use crate::workflow::WorkflowError;

pub use charters::WorkCharter;
pub use control::WorkRuntime;
pub use read_projection::project_record_receipts;
pub use records::WorkEngineRecord;

thread_local! {
    static FLEETS: RefCell<BTreeMap<(PathBuf, String), WeakFleet>> = RefCell::default();
}

/// Failures from session authority, Work records, or execution and storage services.
#[derive(Debug, thiserror::Error)]
pub enum WorkEngineError {
    #[error("Work ledger is not enabled for this session.")]
    LedgerDisabled,
    #[error("Work {} was not found in this session.", .0.0)]
    WorkNotFound(WorkId),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    State(String),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Store(#[from] WorkStoreError),
    #[error(transparent)]
    Commit(#[from] CommitError),
    #[error(transparent)]
    Fleet(#[from] FleetError),
    #[error(transparent)]
    Workflow(#[from] WorkflowError),
    #[error(transparent)]
    Project(#[from] WorkProjectError),
}

impl From<WorkEngineError> for String {
    fn from(error: WorkEngineError) -> Self {
        error.to_string()
    }
}

/// Work operations bound to the same session, authority, and workspace storage.
#[derive(Clone)]
pub struct WorkEngine {
    session: AgentSession,
}

impl AgentSession {
    /// Returns a handle that shares this session’s Work state and authority.
    pub fn work_engine(&self) -> WorkEngine {
        WorkEngine {
            session: self.clone(),
        }
    }
}

impl WorkEngine {
    /// Creates a Work record with an objective and acceptance criteria.
    pub async fn create(
        &self,
        objective: impl Into<String>,
        criteria: Vec<String>,
    ) -> Result<WorkHeader, WorkEngineError> {
        self.ensure_execution()?;
        self.ledger()?;
        self.session
            .create_work(objective, criteria)
            .await
            .map_err(WorkEngineError::State)
    }

    /// Lists Work headers associated with the current session.
    pub async fn list(&self) -> Result<Vec<WorkHeader>, WorkEngineError> {
        Ok(self
            .ledger()?
            .list_work_headers(&self.session.session_id())
            .await?)
    }

    /// Loads a Work header by its session-scoped numeric ID.
    pub async fn status(&self, work_id: WorkId) -> Result<WorkHeader, WorkEngineError> {
        self.ledger()?
            .load_work(&self.session.session_id(), work_id)
            .await?
            .ok_or(WorkEngineError::WorkNotFound(work_id))
    }

    /// Lists persisted execution attempts for a Work item.
    pub async fn runs(&self, work_id: WorkId) -> Result<Vec<WorkRecord>, WorkEngineError> {
        Ok(self
            .ledger()?
            .list_work_runs(&self.session.session_id(), work_id)
            .await?)
    }

    /// Submits the Work for acceptance.
    pub async fn submit(&self, work_id: WorkId) -> Result<WorkHeader, WorkEngineError> {
        self.ensure_execution()?;
        self.session
            .submit_work(work_id)
            .await
            .map_err(WorkEngineError::State)
    }

    /// Evaluates the submitted Work against its recorded acceptance criteria.
    pub async fn verify(&self, work_id: WorkId) -> Result<WorkAcceptanceDecision, WorkEngineError> {
        self.ensure_execution()?;
        self.session
            .verify_work(work_id)
            .await
            .map_err(WorkEngineError::State)
    }

    /// Returns the Work to rework and records the supplied reason, if any.
    pub async fn rework(
        &self,
        work_id: WorkId,
        reason: Option<String>,
    ) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        self.session
            .request_work_rework(work_id, reason)
            .await
            .map_err(WorkEngineError::State)
    }

    /// Closes the Work and optionally archives it.
    pub async fn close(
        &self,
        work_id: WorkId,
        archive: bool,
    ) -> Result<WorkHeader, WorkEngineError> {
        self.ensure_execution()?;
        self.session
            .close_work(work_id, archive)
            .await
            .map_err(WorkEngineError::State)
    }

    /// Creates a new Work item from the specified source item.
    pub async fn fork(&self, work_id: WorkId) -> Result<WorkHeader, WorkEngineError> {
        self.ensure_execution()?;
        self.session
            .fork_work(work_id)
            .await
            .map_err(WorkEngineError::State)
    }

    /// Returns the numeric ID of the Work currently focused in this session.
    pub fn active_work(&self) -> Option<WorkId> {
        self.session.active_work()
    }

    /// Resolves the focused Work to its stable ID, including older focus records.
    pub async fn active_work_uid(&self) -> Result<Option<WorkUid>, WorkEngineError> {
        let entries = self.session.session_manager().get_branch(None);
        if let Some(uid) = active_work_uid_from_entries(&entries) {
            return Ok(Some(WorkUid(uid.into())));
        }
        let Some(id) = crate::work_context::active_work_from_entries(&entries) else {
            return Ok(None);
        };
        Ok(Some(self.status_id(id).await?.uid))
    }

    /// Focuses a writable Work by numeric ID between turns.
    pub async fn focus(&self, work_id: WorkId) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        let session_id = self.session.session_id();
        self.focus_record(self.status_id(work_id).await?, &session_id)
    }

    /// Focuses a writable Work by stable ID between turns.
    pub async fn focus_uid(&self, uid: &WorkUid) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        let session_id = self.session.session_id();
        let record = self.status_uid(uid).await?;
        self.focus_record(record, &session_id)
    }

    fn focus_record(
        &self,
        record: WorkEngineRecord,
        session_id: &str,
    ) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        if !record.is_writable_by(session_id) {
            return Err(WorkEngineError::Refused(format!(
                "Work {} is read-only in this session.",
                record.uid
            )));
        }
        let work_id = record.legacy.as_ref().map(|header| header.work_id);
        self.write_focus(session_id, work_id, Some(&record.uid))
    }

    /// Clears Work focus for subsequent turns.
    pub fn unfocus(&self) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        let session_id = self.session.session_id();
        let entries = self.session.session_manager().get_branch(None);
        if active_work_uid_from_entries(&entries).is_none()
            && crate::work_context::active_work_from_entries(&entries).is_none()
        {
            return Ok(());
        }
        self.write_focus(&session_id, None, None)
    }

    fn write_focus(
        &self,
        session_id: &str,
        work_id: Option<WorkId>,
        uid: Option<&WorkUid>,
    ) -> Result<(), WorkEngineError> {
        if self.session.is_streaming() || self.session.is_compacting() {
            return Err(WorkEngineError::State(
                "Wait for the current turn before switching Work focus.".into(),
            ));
        }
        let mut data = focus_marker_data(work_id);
        data["engineFocus"] = json!(true);
        if let Some(uid) = uid {
            data["workUid"] = json!(uid);
        }
        self.session
            .append_work_control(session_id, ACTIVE_WORK_CUSTOM_TYPE, data)
            .map_err(WorkEngineError::State)
    }

    /// Returns the prompt mode of the owning session.
    pub fn prompt_mode(&self) -> PromptMode {
        self.session.prompt_mode()
    }

    /// Derives the Fleet authority ceiling from the owning session.
    pub fn authority(&self) -> FleetAuthority {
        session_authority(&self.session, "master-pm".into())
    }

    /// The native Fleet and its workspace lease. Retain the handle while using the fleet.
    pub fn fleet(&self) -> Result<Fleet, FleetError> {
        let storage = self.storage()?;
        let session_id = self.session.session_id();
        let durable_id = sha256_hex(session_id.as_bytes());
        let key = (storage.clone(), durable_id.clone());
        FLEETS.with_borrow_mut(|fleets| {
            fleets.retain(|_, fleet| fleet.upgrade().is_some());
            if let Some(fleet) = fleets.get(&key).and_then(WeakFleet::upgrade) {
                return Ok(fleet);
            }
            let fleet = self.session.work_fleet(self.authority());
            fleet.attach_durable(&storage, &durable_id)?;
            fleets.insert(key, fleet.downgrade());
            Ok(fleet)
        })
    }

    /// Lists Fleet roles available in this workspace.
    pub fn roles(&self) -> Vec<RoleEntry> {
        self.role_registry().list()
    }

    /// Dispatch through Fleet, applying the selected assignment for a matching root role.
    pub async fn dispatch(
        &self,
        fleet: &Fleet,
        mut request: SpawnRequest,
    ) -> Result<AgentId, WorkEngineError> {
        self.prepare_dispatch(&mut request)?;
        Ok(fleet.spawn(request).await?)
    }

    /// Prepare charter selection before the caller submits an entire Fleet batch.
    pub fn prepare_dispatch(&self, request: &mut SpawnRequest) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        if request.parent_id.is_none()
            && request.charter.is_none()
            && let Some(selected) = self.active_charter()?
            && selected.charter.base_template == request.role
        {
            request.charter = Some(self.validate_charter(selected.charter)?.charter);
        }
        Ok(())
    }

    fn role_registry(&self) -> RoleRegistry {
        RoleRegistry::for_workspace(Path::new(self.session.session_manager().get_cwd()), true)
            .with_session_trust(self.session.settings_manager())
    }

    fn ensure_execution(&self) -> Result<(), WorkEngineError> {
        self.session.execution_refusal().map_or(Ok(()), |reason| {
            Err(WorkEngineError::Refused(reason.to_string()))
        })
    }

    fn ledger(&self) -> Result<std::sync::Arc<DurableWorkStore>, WorkEngineError> {
        self.session
            .durable_work_store()
            .ok_or(WorkEngineError::LedgerDisabled)
    }

    fn root(&self) -> io::Result<PathBuf> {
        Path::new(self.session.session_manager().get_cwd()).canonicalize()
    }

    fn storage(&self) -> io::Result<PathBuf> {
        let root = self.root()?;
        let workspace_id = sha256_hex(root.as_os_str().as_encoded_bytes());
        Ok(self
            .session
            .settings_manager()
            .agent_dir()
            .join("local-fleet")
            .join(workspace_id))
    }
}
