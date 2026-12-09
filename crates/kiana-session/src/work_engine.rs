//! Session entry point for Work, delegated roles, fleets, and workflow runs.

mod charters;
pub(crate) mod control;
mod storage;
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
use crate::work_context::{ACTIVE_WORK_CUSTOM_TYPE, focus_marker_data};
use crate::work_pm_v2::{WorkProjectError, host_authority::session_authority};
use crate::workflow::WorkflowError;

pub use charters::WorkCharter;

thread_local! {
    static FLEETS: RefCell<BTreeMap<(PathBuf, String), WeakFleet>> = RefCell::default();
}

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
    pub fn work_engine(&self) -> WorkEngine {
        WorkEngine {
            session: self.clone(),
        }
    }
}

impl WorkEngine {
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

    pub async fn list(&self) -> Result<Vec<WorkHeader>, WorkEngineError> {
        Ok(self
            .ledger()?
            .list_work_headers(&self.session.session_id())
            .await?)
    }

    pub async fn status(&self, work_id: WorkId) -> Result<WorkHeader, WorkEngineError> {
        self.ledger()?
            .load_work(&self.session.session_id(), work_id)
            .await?
            .ok_or(WorkEngineError::WorkNotFound(work_id))
    }

    pub async fn runs(&self, work_id: WorkId) -> Result<Vec<WorkRecord>, WorkEngineError> {
        Ok(self
            .ledger()?
            .list_work_runs(&self.session.session_id(), work_id)
            .await?)
    }

    pub async fn submit(&self, work_id: WorkId) -> Result<WorkHeader, WorkEngineError> {
        self.ensure_execution()?;
        self.session
            .submit_work(work_id)
            .await
            .map_err(WorkEngineError::State)
    }

    pub async fn verify(&self, work_id: WorkId) -> Result<WorkAcceptanceDecision, WorkEngineError> {
        self.ensure_execution()?;
        self.session
            .verify_work(work_id)
            .await
            .map_err(WorkEngineError::State)
    }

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

    pub async fn fork(&self, work_id: WorkId) -> Result<WorkHeader, WorkEngineError> {
        self.ensure_execution()?;
        self.session
            .fork_work(work_id)
            .await
            .map_err(WorkEngineError::State)
    }

    pub fn active_work(&self) -> Option<WorkId> {
        self.session.active_work()
    }

    pub async fn focus(&self, work_id: WorkId) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        let session_id = self.session.session_id();
        let header = self
            .ledger()?
            .load_work(&session_id, work_id)
            .await?
            .ok_or(WorkEngineError::WorkNotFound(work_id))?;
        if header.reference_only || header.detached || header.owner_conversation_id != session_id {
            return Err(WorkEngineError::Refused(format!(
                "Work {} is read-only in this session.",
                work_id.0
            )));
        }
        self.write_focus(&session_id, Some(work_id))
    }

    pub fn unfocus(&self) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        let session_id = self.session.session_id();
        if self.active_work().is_none() {
            return Ok(());
        }
        self.write_focus(&session_id, None)
    }

    fn write_focus(
        &self,
        session_id: &str,
        work_id: Option<WorkId>,
    ) -> Result<(), WorkEngineError> {
        if self.session.is_streaming() || self.session.is_compacting() {
            return Err(WorkEngineError::State(
                "Wait for the current turn before switching Work focus.".into(),
            ));
        }
        let mut data = focus_marker_data(work_id);
        data["engineFocus"] = json!(true);
        self.session
            .append_work_control(session_id, ACTIVE_WORK_CUSTOM_TYPE, data)
            .map_err(WorkEngineError::State)
    }

    pub fn prompt_mode(&self) -> PromptMode {
        self.session.prompt_mode()
    }

    pub fn authority(&self) -> FleetAuthority {
        session_authority(&self.session, "master-pm".into())
    }

    /// The native Fleet and its workspace lease. Retain the handle while using the fleet.
    pub fn fleet(&self) -> Result<Fleet, FleetError> {
        let storage = self.storage()?;
        let key = (storage.clone(), self.session.session_id());
        FLEETS.with_borrow_mut(|fleets| {
            fleets.retain(|_, fleet| fleet.upgrade().is_some());
            if let Some(fleet) = fleets.get(&key).and_then(WeakFleet::upgrade) {
                return Ok(fleet);
            }
            let fleet = self.session.work_fleet(self.authority());
            fleet.attach_durable(&storage, "local")?;
            fleets.insert(key, fleet.downgrade());
            Ok(fleet)
        })
    }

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
