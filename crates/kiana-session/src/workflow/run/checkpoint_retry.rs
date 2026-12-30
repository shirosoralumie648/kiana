//! Retry policy for checkpoint I/O under transient contention.

use std::time::Duration;

use tokio::time::{Instant, sleep_until};

use super::{GateDecision, GraphEdit, WorkflowError, WorkflowRun};

impl WorkflowRun {
    pub(crate) async fn authorize(&self) -> Result<(), WorkflowError> {
        if let Some(check) = self.0.host.authorization() {
            check.await.map_err(WorkflowError::Boundary)?;
        }
        Ok(())
    }

    pub(super) fn require_sync_host(&self) -> Result<(), WorkflowError> {
        if self.0.host.authorization().is_some() {
            return Err(WorkflowError::Boundary(
                "This Work requires an asynchronous authorization check.".into(),
            ));
        }
        Ok(())
    }

    /// Apply a graph patch, yielding while the checkpoint manifest is locked.
    pub async fn patch_live_async(&self, edits: &[GraphEdit]) -> Result<u64, WorkflowError> {
        retry_operation(Some(self), || self.apply_patch(edits)).await
    }

    /// Submit a gate decision, yielding while the checkpoint manifest is locked.
    pub async fn decide_gate_async(&self, decision: GateDecision) -> Result<(), WorkflowError> {
        let target = self.gate_target(&self.0.state.borrow())?;
        self.decide_gate_at_async(&target, decision).await
    }

    /// Recheck the exact gate the reviewer saw on every attempt under the run lease.
    pub async fn decide_gate_at_async(
        &self,
        target: &super::GateTarget,
        decision: GateDecision,
    ) -> Result<(), WorkflowError> {
        retry_operation(Some(self), || {
            self.apply_gate_decision(Some(target), decision.clone())
        })
        .await
    }

    /// Invalidate checkpoints for a replay, yielding while the manifest is locked.
    pub async fn replay_node_async(&self, node_id: &str) -> Result<(), WorkflowError> {
        self.replay_node_at_pause_async(node_id, None).await
    }

    pub async fn replay_node_at_pause_async(
        &self,
        node_id: &str,
        expected_pause: Option<&str>,
    ) -> Result<(), WorkflowError> {
        retry_operation(Some(self), || self.apply_replay(node_id, expected_pause)).await
    }
}

pub(super) async fn retry<T>(
    operation: impl FnMut() -> Result<T, WorkflowError>,
) -> Result<T, WorkflowError> {
    // Persisting a completed node records a fact even when authorization
    // changed during its execution. Recheck before the next dispatch.
    retry_operation(None, operation).await
}

async fn retry_operation<T>(
    run: Option<&WorkflowRun>,
    mut operation: impl FnMut() -> Result<T, WorkflowError>,
) -> Result<T, WorkflowError> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut delay = Duration::from_millis(5);
    loop {
        if let Some(run) = run {
            run.authorize().await?;
        }
        match operation() {
            Err(WorkflowError::Checkpoint(error))
                if error.is_lock_busy() && Instant::now() < deadline => {}
            outcome => return outcome,
        }
        sleep_until((Instant::now() + delay).min(deadline)).await;
        delay = (delay * 2).min(Duration::from_millis(50));
    }
}
