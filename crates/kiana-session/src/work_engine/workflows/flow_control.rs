//! Driving workflow runs: advance, cancellation, and the saved-flag watcher.

use super::*;
use tokio_util::sync::CancellationToken;

impl WorkEngine {
    /// Drives a workflow until it blocks or reaches a terminal state.
    pub async fn advance_workflow(
        &self,
        run: &WorkflowRun,
    ) -> Result<WorkflowStatus, WorkEngineError> {
        self.advance_workflow_with_cancel(run, &CancellationToken::new())
            .await
    }

    /// Same as `advance_workflow`, and stops between nodes when `cancel`
    /// fires or when another host marks the saved run cancelled.
    pub(crate) async fn advance_workflow_with_cancel(
        &self,
        run: &WorkflowRun,
        cancel: &CancellationToken,
    ) -> Result<WorkflowStatus, WorkEngineError> {
        let (status, _) = self.advance_observing_cancel(run, cancel).await?;
        Ok(status)
    }

    /// A stop from another host can cancel only the linked token while the
    /// cursor still reports the original failure. Return both observations.
    pub(super) async fn advance_observing_cancel(
        &self,
        run: &WorkflowRun,
        cancel: &CancellationToken,
    ) -> Result<(WorkflowStatus, bool), WorkEngineError> {
        self.ensure_execution()?;
        self.ensure_workflow_scope(run.allowed_scope())?;
        let linked = cancel.child_token();
        if self.load_run(run.id()).is_ok_and(|saved| saved.cancelled) {
            linked.cancel();
        }
        let run_id = run.id().to_owned();
        let watcher = async {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                if self.load_run(&run_id).is_ok_and(|saved| saved.cancelled) {
                    linked.cancel();
                }
            }
        };
        let status = tokio::select! {
            result = run.run_until_blocked_with_cancel(&linked) => result?,
            _ = watcher => unreachable!("the cancellation watcher never returns"),
        };
        if linked.is_cancelled() && !matches!(&status, WorkflowStatus::Finished { .. }) {
            self.cancel_workflow(run.id())?;
        }
        if let WorkflowStatus::Finished { outcome, .. } = &status {
            self.publish_command_receipts(run, *outcome).await?;
        }
        Ok((status, linked.is_cancelled()))
    }
}
