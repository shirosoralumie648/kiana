//! Finalize local executions and their worktree ownership.

use super::*;

pub(super) fn finalize(
    entry: &AgentEntry,
    tasks: &TaskBoard,
    outcome: Option<Result<FleetRead, FleetError>>,
) {
    let mut state = entry.state.borrow_mut();
    if let Some(started) = state.started.take() {
        state.elapsed += started.elapsed();
    }
    state.current_tool = None;
    state.needs_approval = false;
    state.status = match state.stop.take() {
        Some(StopRequest::Pause) => {
            if let Some(Ok(read)) = outcome {
                state.read = read;
            }
            AgentStatus::Paused
        }
        Some(StopRequest::Cancel(policy)) => {
            cleanup(&mut state, policy);
            AgentStatus::Cancelled
        }
        Some(StopRequest::Budget) => {
            state.record_failure("agent budget exhausted".into());
            AgentStatus::Failed
        }
        None => match outcome {
            Some(Ok(read)) => {
                state.read = read;
                AgentStatus::Completed
            }
            Some(Err(err)) => {
                state.record_failure(err.to_string());
                AgentStatus::Failed
            }
            None => AgentStatus::Cancelled,
        },
    };
    if state.status.is_terminal() {
        state.pending_patch = None;
        tasks.release(state.id);
    }
    entry.changed.notify_waiters();
}

pub(super) fn cleanup(state: &mut AgentState, policy: CancelPolicy) {
    state.cleanup_error = None;
    if policy == CancelPolicy::Cleanup
        && let Some(workspace) = &state.workspace
    {
        match workspace.cleanup() {
            Ok(()) => state.workspace = None,
            Err(err) => state.cleanup_error = Some(err.to_string()),
        }
    }
}

impl AgentState {
    pub(super) fn record_failure(&mut self, reason: String) {
        let receipt = self.read.receipt.get_or_insert_with(FleetReceipt::default);
        receipt.conclusion = "Failed".to_owned();
        receipt.unknowns_and_risks.push(reason);
    }
}
