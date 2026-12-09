//! Retry policy for checkpoint I/O under transient contention.

use std::time::Duration;

use tokio::time::{Instant, sleep_until};

use super::{GateDecision, GraphEdit, WorkflowError, WorkflowRun};

impl WorkflowRun {
    /// Apply a graph patch, yielding while the checkpoint manifest is locked.
    pub async fn patch_live_async(&self, edits: &[GraphEdit]) -> Result<u64, WorkflowError> {
        retry(|| self.patch_live(edits)).await
    }

    /// Submit a gate decision, yielding while the checkpoint manifest is locked.
    pub async fn decide_gate_async(&self, decision: GateDecision) -> Result<(), WorkflowError> {
        retry(|| self.decide_gate(decision.clone())).await
    }

    /// Invalidate checkpoints for a replay, yielding while the manifest is locked.
    pub async fn replay_node_async(&self, node_id: &str) -> Result<(), WorkflowError> {
        retry(|| self.replay_node(node_id)).await
    }
}

pub(super) async fn retry<T>(
    mut operation: impl FnMut() -> Result<T, WorkflowError>,
) -> Result<T, WorkflowError> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut delay = Duration::from_millis(5);
    loop {
        match operation() {
            Err(WorkflowError::Checkpoint(error))
                if error.is_lock_busy() && Instant::now() < deadline => {}
            outcome => return outcome,
        }
        sleep_until((Instant::now() + delay).min(deadline)).await;
        delay = (delay * 2).min(Duration::from_millis(50));
    }
}
