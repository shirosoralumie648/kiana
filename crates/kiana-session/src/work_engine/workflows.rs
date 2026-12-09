//! Session authority, run discovery, and lifecycle controls for Work workflows.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fleet::{Fleet, scope};
use crate::subagent::result::sha256_hex;
use crate::work_d0::{PlanRevision, WorkUid};
use crate::work_pm_v2::{
    ChangeApproval, ChangeRecord, WeakWorkProject, WorkActor, WorkPackage, WorkPhase, WorkProject,
    WorkWorkflowRequest,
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
struct SavedRun {
    definition: Value,
    inputs: Value,
    scope: Vec<String>,
    work_uid: Option<WorkUid>,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    governance: Option<SavedGovernance>,
    created_at_ms: u64,
    cancelled: bool,
}

#[derive(Serialize, Deserialize)]
struct SavedGovernance {
    revision: PlanRevision,
    packages: Vec<WorkPackage>,
}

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

    /// Lists workflow run identifiers visible to this session.
    pub fn workflow_runs(&self) -> Result<Vec<String>, WorkEngineError> {
        let mut ids = storage::list(&self.run_directory()?, ".json")?;
        ids.retain(|id| valid_id(id));
        Ok(ids)
    }

    /// Starts a workflow with the session Fleet as its execution host.
    pub fn start_workflow(
        &self,
        fleet: &Fleet,
        definition: WorkflowDefinition,
        run_id: &str,
        inputs: Value,
    ) -> Result<WorkflowRun, WorkEngineError> {
        let host = Rc::new(FleetWorkflowHost::for_session(
            fleet.clone(),
            self.session.clone(),
            self.root()?,
        ));
        self.start_run(
            definition,
            run_id,
            inputs,
            self.authority().rules.write_scope,
            host,
            None,
        )
    }

    /// Starts a workflow that dispatches through governed Work.
    pub fn start_governed_workflow(
        &self,
        project: &WorkProject,
        request: WorkWorkflowRequest,
    ) -> Result<WorkflowRun, WorkEngineError> {
        self.ensure_execution()?;
        let (host, scope) =
            project.prepare_workflow_host(WorkActor::MasterPm, request.packages.clone())?;
        let revision = project
            .plan()
            .ok_or_else(|| WorkEngineError::State("Work plan is missing.".into()))?
            .revision;
        let host = host.with_command_host(self.workflow_host(&project.fleet())?);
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
                },
            )),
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
            owner: Some(self.session.session_id()),
            governance,
            created_at_ms: crate::approval_broker::now_ms(),
            cancelled: false,
        };
        let run = WorkflowRun::new(definition, run_id, inputs, scope, checkpoints, host)?;
        storage::save(&path, &saved)?;
        self.register_run(&run, lease)?;
        Ok(run)
    }

    /// Reads the status of a live or recorded workflow run.
    pub fn workflow_status(&self, id: &str) -> Result<WorkflowStatus, WorkEngineError> {
        let (id, saved) = self.find_run(id)?;
        if saved.cancelled {
            return Ok(WorkflowStatus::Failed {
                node_id: id,
                message: "workflow run cancelled".into(),
            });
        }
        if let Some((_, run)) = self.live_run(&id)? {
            return Ok(run.status());
        }
        let run = self.restore_run(&id, saved, Rc::new(InspectOnly))?;
        Ok(run.inspect_status()?)
    }

    /// Returns the governed Work identifier attached to the run, when present.
    pub fn workflow_work_uid(&self, id: &str) -> Result<Option<WorkUid>, WorkEngineError> {
        self.find_run(id).map(|(_, saved)| saved.work_uid)
    }

    /// Opens a workflow run from persisted state or reuses its live handle.
    pub fn resume_workflow(&self, fleet: &Fleet, id: &str) -> Result<WorkflowRun, WorkEngineError> {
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
            run.resume_downstream();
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

    fn resume_workflow_host(
        &self,
        fleet: &Fleet,
        saved: &SavedRun,
    ) -> Result<Rc<dyn WorkflowHost>, WorkEngineError> {
        let command_host = self.workflow_host(fleet)?;
        let Some(governance) = &saved.governance else {
            if saved.work_uid.is_some() {
                return Err(WorkEngineError::State(
                    "The saved Work has no authenticated project snapshot.".into(),
                ));
            }
            return Ok(Rc::new(command_host));
        };
        let project = self.executable_project(fleet, saved, governance.revision)?;
        let (host, _) =
            project.prepare_workflow_host(WorkActor::MasterPm, governance.packages.clone())?;
        Ok(Rc::new(host.with_command_host(command_host)))
    }

    fn executable_project(
        &self,
        fleet: &Fleet,
        saved: &SavedRun,
        revision: PlanRevision,
    ) -> Result<WorkProject, WorkEngineError> {
        let project = self.restore_saved_project(fleet, saved)?;
        if project.plan().is_none_or(|plan| plan.revision != revision) {
            return Err(WorkEngineError::State(
                "The saved workflow's Work plan revision is stale.".into(),
            ));
        }
        if !matches!(project.phase(), WorkPhase::Planned | WorkPhase::Executing) {
            return Err(WorkEngineError::State(
                "The governed workflow awaits change review.".into(),
            ));
        }
        Ok(project)
    }

    fn restore_saved_project(
        &self,
        fleet: &Fleet,
        saved: &SavedRun,
    ) -> Result<WorkProject, WorkEngineError> {
        let uid = saved
            .work_uid
            .as_ref()
            .filter(|_| saved.governance.is_some())
            .ok_or_else(|| {
                WorkEngineError::State("The saved workflow has no governed Work snapshot.".into())
            })?;
        let path = self.project_path(uid)?;
        if let Some(project) = LIVE_PROJECTS
            .with_borrow(|projects| projects.get(&path).and_then(WeakWorkProject::upgrade))
        {
            return Ok(project);
        }
        let project = WorkProject::restore_snapshot(&path, uid, fleet.clone(), self.authority())?;
        remember_project(path, &project);
        Ok(project)
    }

    fn project_path(&self, uid: &WorkUid) -> io::Result<PathBuf> {
        Ok(self
            .storage()?
            .join("projects")
            .join(sha256_hex(self.session.session_id().as_bytes()))
            .join(format!("{}.json", sha256_hex(uid.as_str().as_bytes()))))
    }

    fn workflow_host(&self, fleet: &Fleet) -> Result<FleetWorkflowHost, WorkEngineError> {
        Ok(FleetWorkflowHost::for_session(
            fleet.clone(),
            self.session.clone(),
            self.root()?,
        ))
    }

    pub fn cancel_workflow(&self, id: &str) -> Result<(), WorkEngineError> {
        self.ensure_execution()?;
        let (id, saved) = self.find_run(id)?;
        self.require_saved_owner(&id, &saved)?;
        if saved.cancelled {
            return Ok(());
        }
        let live = self.live_run(&id)?;
        let _lease = match &live {
            Some((owner, _)) => {
                self.require_run_owner(&id, owner)?;
                None
            }
            None => Some(self.run_lease(&id)?),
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

    /// Drives a workflow until it blocks or reaches a terminal state.
    pub async fn advance_workflow(
        &self,
        run: &WorkflowRun,
    ) -> Result<WorkflowStatus, WorkEngineError> {
        self.ensure_execution()?;
        self.ensure_workflow_scope(run.allowed_scope())?;
        Ok(run.run_until_blocked().await?)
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

    fn find_run(&self, id: &str) -> Result<(String, SavedRun), WorkEngineError> {
        match self.load_run(id) {
            Ok(saved) => return Ok((id.to_owned(), saved)),
            Err(WorkEngineError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
        let mut found = None;
        for run_id in self.workflow_runs()? {
            let saved = self.load_run(&run_id)?;
            if saved.definition.get("id").and_then(Value::as_str) == Some(id)
                && found
                    .as_ref()
                    .is_none_or(|(_, time, _)| saved.created_at_ms >= *time)
            {
                found = Some((run_id, saved.created_at_ms, saved));
            }
        }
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

    fn register_run(&self, run: &WorkflowRun, lease: File) -> Result<(), WorkEngineError> {
        let key = (self.run_directory()?, run.id().to_owned());
        run.hold_lease(lease);
        LIVE_RUNS.with_borrow_mut(|runs| {
            runs.retain(|_, (_, run)| run.upgrade().is_some());
            runs.insert(key, (self.session.session_id(), run.downgrade()));
        });
        Ok(())
    }

    fn live_run(&self, id: &str) -> Result<Option<(String, WorkflowRun)>, WorkEngineError> {
        let key = (self.run_directory()?, id.to_owned());
        Ok(LIVE_RUNS.with_borrow(|runs| {
            let (session, run) = runs.get(&key)?;
            Some((session.clone(), run.upgrade()?))
        }))
    }

    fn require_run_owner(&self, id: &str, owner: &str) -> Result<(), WorkEngineError> {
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
        Ok(())
    }

    fn run_directory(&self) -> io::Result<PathBuf> {
        Ok(self.storage()?.join("workflows").join("sessions"))
    }

    fn run_path(&self, id: &str) -> Result<PathBuf, WorkEngineError> {
        check_id(id)?;
        Ok(self.run_directory()?.join(format!("{id}.json")))
    }

    fn run_lease(&self, id: &str) -> Result<File, WorkEngineError> {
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

struct InspectOnly;

fn remember_project(path: PathBuf, project: &WorkProject) {
    LIVE_PROJECTS.with_borrow_mut(|projects| {
        projects.retain(|_, project| project.upgrade().is_some());
        projects.insert(path, project.downgrade());
    });
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for InspectOnly {
    async fn agent(&self, _: AgentInvocation) -> Result<Value, String> {
        Err("workflow inspection cannot execute nodes".into())
    }

    async fn command(&self, _: CommandInvocation) -> Result<CommandOutput, String> {
        Err("workflow inspection cannot execute nodes".into())
    }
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
