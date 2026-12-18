//! Resolve persistent Work projects and hosts when a workflow resumes.

use super::*;

impl WorkEngine {
    pub(super) fn resume_workflow_host(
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
        let mut host = host.with_command_host(command_host);
        if governance.focused || governance.work_revision.is_some() {
            let revision = governance.work_revision.ok_or_else(|| WorkEngineError::State(
                "This workflow has no saved Work revision. Review its plan before starting a new run.".into()
            ))?;
            host = host.with_work_owner(self.session.clone(), revision);
        }
        Ok(Rc::new(host))
    }

    pub(super) fn executable_project(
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

    pub(super) fn restore_saved_project(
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
        let restore =
            |project: WorkProject| match saved.governance.as_ref().and_then(|g| g.strategy) {
                Some(strategy) => project.for_workflow(strategy),
                None => project,
            };
        if let Some(project) = LIVE_PROJECTS
            .with_borrow(|projects| projects.get(&path).and_then(WeakWorkProject::upgrade))
        {
            return Ok(restore(project));
        }
        let project = WorkProject::restore_snapshot(&path, uid, fleet.clone(), self.authority())?;
        remember_project(path, &project);
        Ok(restore(project))
    }

    pub(super) fn project_path(&self, uid: &WorkUid) -> io::Result<PathBuf> {
        Ok(self
            .storage()?
            .join("projects")
            .join(sha256_hex(self.session.session_id().as_bytes()))
            .join(format!("{}.json", sha256_hex(uid.as_str().as_bytes()))))
    }

    pub(super) fn workflow_host(
        &self,
        fleet: &Fleet,
    ) -> Result<FleetWorkflowHost, WorkEngineError> {
        Ok(FleetWorkflowHost::for_session(
            fleet.clone(),
            self.session.clone(),
            self.root()?,
        ))
    }
}
