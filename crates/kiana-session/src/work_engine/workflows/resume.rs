//! Explicit workflow resume with authorization and pause identity checks.

use super::*;

impl WorkEngine {
    /// Only a deliberate resume may release the paused downstream nodes.
    pub async fn resume_workflow_checked(
        &self,
        fleet: &Fleet,
        id: &str,
    ) -> Result<WorkflowRun, WorkEngineError> {
        self.resume_workflow_checked_at(fleet, id, None).await
    }

    /// Resume after authorizing and checking the identity of the observed pause.
    pub async fn resume_workflow_checked_at(
        &self,
        fleet: &Fleet,
        id: &str,
        expected_pause_id: Option<&str>,
    ) -> Result<WorkflowRun, WorkEngineError> {
        let run = self.attach_workflow(fleet, id)?;
        run.authorize().await?;
        self.require_saved_owner(run.id(), &self.load_run(run.id())?)?;
        run.resume_downstream_at(expected_pause_id)?;
        Ok(run)
    }
}
