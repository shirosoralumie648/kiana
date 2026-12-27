//! Session authority, run discovery, and lifecycle controls for Work workflows.

use crate::work_engine::storage::WorkLease;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use kiana_resources::system_prompt::PromptMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fleet::{Fleet, scope};
use crate::subagent::result::sha256_hex;
use crate::work_d0::{PlanRevision, WorkUid};
use crate::work_pm_v2::{
    ChangeApproval, ChangeRecord, WeakWorkProject, WorkActor, WorkPackage, WorkPhase, WorkProject,
    WorkStrategy, WorkWorkflowRequest,
};
use crate::workflow::{
    AgentInvocation, CommandInvocation, CommandOutput, FleetWorkflowHost, WeakWorkflowRun,
    WorkflowDefinition, WorkflowError, WorkflowHost, WorkflowRun, WorkflowStatus,
};

use super::{WorkEngine, WorkEngineError, storage};

type LiveRuns = BTreeMap<(PathBuf, String), (String, WeakWorkflowRun)>;

thread_local! {
    static LIVE_RUNS: RefCell<LiveRuns> = RefCell::default();
    static LIVE_PROJECTS: RefCell<BTreeMap<PathBuf, WeakWorkProject>> = RefCell::default();
}

#[derive(Serialize, Deserialize)]
pub(super) struct SavedRun {
    pub(super) definition: Value,
    pub(super) inputs: Value,
    pub(super) scope: Vec<String>,
    pub(super) work_uid: Option<WorkUid>,
    #[serde(default)]
    pub(super) owner: Option<String>,
    #[serde(default)]
    governance: Option<SavedGovernance>,
    pub(super) created_at_ms: u64,
    pub(super) cancelled: bool,
}

#[derive(Serialize, Deserialize)]
struct SavedGovernance {
    revision: PlanRevision,
    packages: Vec<WorkPackage>,
    /// A start bound to a selected Work retains the PM conversation boundary.
    /// An explicit Work request in Agent retains its direct session boundary.
    #[serde(default)]
    focused: bool,
    /// Revision of the user's Work ledger, distinct from the project's
    /// internal plan revision and from the workflow graph revision.
    #[serde(default)]
    work_revision: Option<u64>,
    /// Older runs obtain their strategy from the Work initiation snapshot.
    #[serde(default)]
    strategy: Option<WorkStrategy>,
}

mod flow_control;
mod focused;
mod governance;
mod inspection;
mod receipts;
pub(crate) mod user_flow;
pub use focused::WorkWorkflowTarget;
pub use inspection::WorkflowInspection;
pub use receipts::WorkflowCheck;

impl WorkEngine {
    /// Opens the checkpoint store used by workflows in this workspace.
    pub fn workflow_checkpoints(&self) -> io::Result<WorkflowCheckpointStore> {
        Ok(WorkflowCheckpointStore::new(
            self.storage()?.join("workflows"),
        ))
    }

    /// Lists workflow definition identifiers available in this workspace.
    pub fn workflow_ids(&self) -> Result<Vec<String>, WorkEngineError> {
        let directory = match self.workflow_directory() {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut ids = storage::list(&directory, ".yaml")?;
        ids.retain(|id| valid_id(id));
        Ok(ids)
    }

    /// Loads a workflow definition from the workspace’s `.kiana/workflows` directory.
    pub fn workflow_definition(&self, id: &str) -> Result<WorkflowDefinition, WorkEngineError> {
        check_id(id)?;
        let path = self.workflow_directory()?.join(format!("{id}.yaml"));
        let yaml = storage::read_text(&path, 1024 * 1024)?;
        let definition = WorkflowDefinition::from_yaml(&yaml)?;
        if definition.id() != id {
            return Err(WorkEngineError::Invalid(
                "Workflow ID does not match its filename.".into(),
            ));
        }
        Ok(definition)
    }

    pub fn start_workflow(
        &self,
        fleet: &Fleet,
        definition: WorkflowDefinition,
        run_id: &str,
        inputs: Value,
    ) -> Result<WorkflowRun, WorkEngineError> {
        let owner = Some(self.session.session_id());
        self.start_with_owner(fleet, definition, run_id, inputs, owner)
    }

    pub(super) fn start_with_owner(
        &self,
        fleet: &Fleet,
        definition: WorkflowDefinition,
        run_id: &str,
        inputs: Value,
        owner: Option<String>,
    ) -> Result<WorkflowRun, WorkEngineError> {
        if self.on_pm_home() || self.prompt_mode() == PromptMode::WorkMasterPm {
            let message = "Select a Work and start a governed workflow with its authorized budget.";
            return Err(WorkEngineError::Refused(message.into()));
        }
        let host = Rc::new(self.workflow_host(fleet)?);
        self.start_run(
            definition,
            run_id,
            inputs,
            self.authority().rules.write_scope,
            host,
            None,
            owner,
        )
    }

    /// Starts a workflow that dispatches through governed Work.
    pub fn start_governed_workflow(
        &self,
        project: &WorkProject,
        request: WorkWorkflowRequest,
    ) -> Result<WorkflowRun, WorkEngineError> {
        self.start_bound_workflow(project, request, None, false)
    }

    /// A client creating or explicitly naming a Work from outside the PM
    /// conversation still binds execution to its observed ledger revision.
    pub fn start_recorded_workflow(
        &self,
        project: &WorkProject,
        request: WorkWorkflowRequest,
        expected_revision: u64,
    ) -> Result<WorkflowRun, WorkEngineError> {
        self.start_bound_workflow(project, request, Some(expected_revision), false)
    }

    fn start_bound_workflow(
        &self,
        project: &WorkProject,
        request: WorkWorkflowRequest,
        work_revision: Option<u64>,
        focused: bool,
    ) -> Result<WorkflowRun, WorkEngineError> {
        self.ensure_execution()?;
        if !self.visible_in_conversation(focused.then_some(project.work_uid())) {
            return Err(WorkEngineError::Refused(
                "Select the Work that owns this workflow.".into(),
            ));
        }
        let (host, scope) =
            project.prepare_workflow_host(WorkActor::MasterPm, request.packages.clone())?;
        let revision = project
            .plan()
            .ok_or_else(|| WorkEngineError::State("Work plan is missing.".into()))?
            .revision;
        let mut host = host.with_command_host(self.workflow_host(&project.fleet())?);
        if let Some(version) = work_revision {
            host = host.with_work_owner(self.session.clone(), version);
        }
        self.start_run(
            request.definition,
            &request.run_id,
            request.inputs,
            scope,
            Rc::new(host),
            Some((
                project,
                SavedGovernance {
                    revision,
                    packages: request.packages,
                    focused,
                    work_revision,
                    strategy: Some(project.strategy()),
                },
            )),
            Some(self.session.session_id()),
        )
    }

    fn start_run(
        &self,
        definition: WorkflowDefinition,
        run_id: &str,
        inputs: Value,
        scope: Vec<String>,
        host: Rc<dyn WorkflowHost>,
        governed: Option<(&WorkProject, SavedGovernance)>,
        owner: Option<String>,
    ) -> Result<WorkflowRun, WorkEngineError> {
        self.ensure_execution()?;
        let path = self.run_path(run_id)?;
        let lease = self.run_lease(run_id)?;
        let checkpoints = self.workflow_checkpoints()?;
        if path.try_exists()?
            || !checkpoints
                .load_run(run_id)
                .map_err(WorkflowError::from)?
                .is_empty()
            || checkpoints
                .load_graph(run_id)
                .map_err(WorkflowError::from)?
                .is_some()
        {
            return Err(WorkEngineError::State(format!(
                "Workflow run {run_id:?} already exists."
            )));
        }
        let (work_uid, governance) = match governed {
            Some((project, governance)) => {
                let uid = project.work_uid().clone();
                let path = self.project_path(&uid)?;
                project.bind_snapshot(&path)?;
                remember_project(path, project);
                (Some(uid), Some(governance))
            }
            None => (None, None),
        };
        let saved = SavedRun {
            definition: definition.as_value().clone(),
            inputs: inputs.clone(),
            scope: scope.clone(),
            work_uid,
            owner,
            governance,
            created_at_ms: crate::approval_broker::now_ms(),
            cancelled: false,
        };
        let run = WorkflowRun::new(definition, run_id, inputs, scope, checkpoints, host)?;
        storage::save(&path, &saved)?;
        self.register_run(&run, lease)?;
        Ok(run)
    }

    /// Compatibility handle. The executor still checks authority before
    /// advancing. Interactive clients use `resume_workflow_checked` below.
    pub fn resume_workflow(&self, fleet: &Fleet, id: &str) -> Result<WorkflowRun, WorkEngineError> {
        let run = self.attach_workflow(fleet, id)?;
        run.resume_downstream();
        Ok(run)
    }

    /// Only a deliberate resume may release the paused downstream nodes.
    pub async fn resume_workflow_checked(
        &self,
        fleet: &Fleet,
        id: &str,
    ) -> Result<WorkflowRun, WorkEngineError> {
        let run = self.attach_workflow(fleet, id)?;
        run.authorize().await?;
        self.require_saved_owner(run.id(), &self.load_run(run.id())?)?;
        run.resume_downstream();
        Ok(run)
    }

    /// Attach a control handle without releasing a pause or accepting a gate.
    pub fn attach_workflow(&self, fleet: &Fleet, id: &str) -> Result<WorkflowRun, WorkEngineError> {
        self.ensure_execution()?;
        let (id, saved) = self.find_run(id)?;
        self.require_saved_owner(&id, &saved)?;
        if saved.cancelled {
            return Err(WorkEngineError::State(format!(
                "Workflow run {id:?} was cancelled."
            )));
        }
        self.ensure_workflow_scope(&saved.scope)?;
        if let Some((owner, run)) = self.live_run(&id)? {
            self.require_run_owner(&id, &owner)?;
            if let Some(governance) = &saved.governance {
                self.executable_project(fleet, &saved, governance.revision)?;
            }
            return Ok(run);
        }
        let lease = self.run_lease(&id)?;
        let saved = self.load_run(&id)?;
        self.require_saved_owner(&id, &saved)?;
        if saved.cancelled {
            return Err(WorkEngineError::State(format!(
                "Workflow run {id:?} was cancelled."
            )));
        }
        self.ensure_workflow_scope(&saved.scope)?;
        let host = self.resume_workflow_host(fleet, &saved)?;
        let run = self.restore_run(&id, saved, host)?;
        run.inspect_status()?;
        self.register_run(&run, lease)?;
        Ok(run)
    }

    /// Reopen governance for review after the originating workflow host has exited.
    pub fn restore_governed_project(
        &self,
        fleet: &Fleet,
        id: &str,
    ) -> Result<WorkProject, WorkEngineError> {
        self.ensure_execution()?;
        let (id, saved) = self.find_run(id)?;
        self.require_saved_owner(&id, &saved)?;
        self.restore_saved_project(fleet, &saved)
    }

    pub fn pending_changes(
        &self,
        fleet: &Fleet,
        workflow_id: &str,
    ) -> Result<Vec<ChangeRecord>, WorkEngineError> {
        Ok(self
            .restore_governed_project(fleet, workflow_id)?
            .pending_changes())
    }

    pub fn approve_change(
        &self,
        fleet: &Fleet,
        workflow_id: &str,
        change_id: &str,
        approval: ChangeApproval,
    ) -> Result<ChangeRecord, WorkEngineError> {
        Ok(self
            .restore_governed_project(fleet, workflow_id)?
            .approve_change(change_id, approval)?)
    }

    pub fn reject_change(
        &self,
        fleet: &Fleet,
        workflow_id: &str,
        change_id: &str,
        approval: ChangeApproval,
    ) -> Result<(), WorkEngineError> {
        Ok(self
            .restore_governed_project(fleet, workflow_id)?
            .reject_change(change_id, approval)?)
    }

    /// Marks the run cancelled. A run held by another host (no lease) still
    /// records the flag: the owning loop polls it and stops at the next node.
    pub fn cancel_workflow(&self, id: &str) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        let (id, saved) = self.find_run(id)?;
        if saved.cancelled {
            return Ok(());
        }
        let live = self.live_run(&id)?;
        if let Some((owner, _)) = &live
            && saved.owner.is_some()
        {
            self.require_run_owner(&id, owner)?;
        }
        let _lease = if live.is_none() {
            match self.run_lease(&id) {
                Ok(lease) => Some(lease),
                Err(WorkEngineError::State(_)) => None,
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        if matches!(self.workflow_status(&id)?, WorkflowStatus::Finished { .. }) {
            return Err(WorkEngineError::State(format!(
                "Workflow run {id:?} is already finished."
            )));
        }
        let mut saved = self.load_run(&id)?;
        saved.cancelled = true;
        storage::save(&self.run_path(&id)?, &saved)?;
        if let Some((_, run)) = live {
            run.cancel();
        }
        Ok(())
    }

    fn ensure_workflow_scope(&self, allowed: &[String]) -> Result<(), WorkEngineError> {
        if !scope::within(allowed, &self.authority().rules.write_scope) {
            return Err(WorkEngineError::Refused(
                "Saved workflow scope exceeds current session authority.".into(),
            ));
        }
        Ok(())
    }

    fn restore_run(
        &self,
        id: &str,
        saved: SavedRun,
        host: Rc<dyn WorkflowHost>,
    ) -> Result<WorkflowRun, WorkEngineError> {
        let definition = WorkflowDefinition::from_value(saved.definition)?;
        Ok(WorkflowRun::new(
            definition,
            id,
            saved.inputs,
            saved.scope,
            self.workflow_checkpoints()?,
            host,
        )?)
    }

    pub(super) fn find_run(&self, id: &str) -> Result<(String, SavedRun), WorkEngineError> {
        match self.load_run(id) {
            Ok(saved) => {
                self.require_saved_owner(id, &saved)?;
                return Ok((id.to_owned(), saved));
            }
            Err(WorkEngineError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
        let mut found = None;
        self.visit_runs(|run_id, saved| {
            if saved.definition.get("id").and_then(Value::as_str) == Some(id)
                && found
                    .as_ref()
                    .is_none_or(|(_, time, _)| saved.created_at_ms >= *time)
            {
                found = Some((run_id, saved.created_at_ms, saved));
            }
        })?;
        if let Some((id, _, saved)) = found {
            return Ok((id, saved));
        }
        let checkpoint_count = self
            .workflow_checkpoints()?
            .load_run(id)
            .map_err(WorkflowError::from)?
            .len();
        if checkpoint_count > 0 {
            return Err(WorkEngineError::State(format!(
                "Workflow run {id:?} has {checkpoint_count} saved node checkpoints. Its original definition and inputs are unavailable."
            )));
        }
        Err(missing_run(id))
    }

    fn load_run(&self, id: &str) -> Result<SavedRun, WorkEngineError> {
        match storage::load(&self.run_path(id)?) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(missing_run(id)),
            result => Ok(result?),
        }
    }

    fn register_run(&self, run: &WorkflowRun, lease: WorkLease) -> Result<(), WorkEngineError> {
        let key = (self.run_directory()?, run.id().to_owned());
        run.hold_lease(lease);
        self.attach_workflow_events(run);
        LIVE_RUNS.with_borrow_mut(|runs| {
            runs.retain(|_, (_, run)| run.upgrade().is_some());
            runs.insert(key, (self.session.session_id(), run.downgrade()));
        });
        Ok(())
    }

    pub(super) fn live_run(
        &self,
        id: &str,
    ) -> Result<Option<(String, WorkflowRun)>, WorkEngineError> {
        let key = (self.run_directory()?, id.to_owned());
        Ok(LIVE_RUNS.with_borrow(|runs| {
            let (session, run) = runs.get(&key)?;
            Some((session.clone(), run.upgrade()?))
        }))
    }

    pub(crate) fn live_workflow_summaries(&self) -> Vec<(String, WorkflowStatus, u64)> {
        let session_id = self.session.session_id();
        LIVE_RUNS.with_borrow(|runs| {
            runs.iter()
                .filter_map(|((_, run_id), (owner, weak))| {
                    if owner != &session_id {
                        return None;
                    }
                    let run = weak.upgrade()?;
                    Some((run_id.clone(), run.status(), run.graph_revision()))
                })
                .collect()
        })
    }

    pub(super) fn require_run_owner(&self, id: &str, owner: &str) -> Result<(), WorkEngineError> {
        if self.session.session_id() != owner {
            return Err(WorkEngineError::Refused(format!(
                "Workflow run {id:?} is controlled by another session."
            )));
        }
        Ok(())
    }

    fn require_saved_owner(&self, id: &str, saved: &SavedRun) -> Result<(), WorkEngineError> {
        if let Some(owner) = &saved.owner {
            self.require_run_owner(id, owner)?;
        }
        let detached = saved.governance.as_ref().is_some_and(|gov| !gov.focused);
        if !(self.visible_in_conversation(saved.work_uid.as_ref())
            || detached && self.visible_in_conversation(None))
        {
            return Err(WorkEngineError::Refused(
                "Select the conversation that owns this workflow.".into(),
            ));
        }
        Ok(())
    }

    fn run_directory(&self) -> io::Result<PathBuf> {
        Ok(self.storage()?.join("workflows").join("sessions"))
    }

    fn run_path(&self, id: &str) -> Result<PathBuf, WorkEngineError> {
        check_id(id)?;
        Ok(self.run_directory()?.join(format!("{id}.json")))
    }

    fn run_lease(&self, id: &str) -> Result<WorkLease, WorkEngineError> {
        let directory = self.run_directory()?;
        fs::create_dir_all(&directory)?;
        match storage::try_lease(&directory.join(format!("{id}.lease"))) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Err(WorkEngineError::State(
                format!("Workflow run {id:?} is controlled by another host."),
            )),
            result => Ok(result?),
        }
    }

    fn workflow_directory(&self) -> io::Result<PathBuf> {
        let root = self.root()?;
        let project = root.join(".kiana");
        let directory = project.join("workflows");
        require_directory(&project)?;
        require_directory(&directory)?;
        Ok(directory)
    }
}
fn remember_project(path: PathBuf, project: &WorkProject) {
    LIVE_PROJECTS.with_borrow_mut(|projects| {
        projects.retain(|_, project| project.upgrade().is_some());
        projects.insert(path, project.downgrade());
    });
}

fn require_directory(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "workflow directory is not a regular directory",
        ));
    }
    Ok(())
}

fn missing_run(id: &str) -> WorkEngineError {
    WorkEngineError::NotFound(format!("No saved workflow run matches {id:?}."))
}

fn check_id(id: &str) -> Result<(), WorkEngineError> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(WorkEngineError::Invalid("Invalid workflow ID.".into()))
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
