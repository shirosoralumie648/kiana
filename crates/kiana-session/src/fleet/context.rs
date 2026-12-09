use std::path::PathBuf;
use std::rc::Weak;

use futures::future::LocalBoxFuture;
use tokio_util::sync::CancellationToken;

use crate::subagent::IsolatedWorkspace;

use super::{
    AgentConfiguration, AgentEntry, AgentId, AgentStatus, Fleet, FleetError, FleetInner,
    FleetMessage, FleetRead, HandoffSnapshot, StopRequest,
};

/// A host executor running on the same LocalSet as its fleet. Use the passed
/// scope and permissions to guard tool dispatch and observe configuration revisions.
pub trait FleetExecutor {
    fn run(&self, context: FleetContext) -> LocalBoxFuture<'_, Result<FleetRead, FleetError>>;

    /// Await cooperative teardown for a bounded interval before releasing the worktree.
    fn drains_on_cancel(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Default)]
pub struct FleetProgress {
    pub current_tool: Option<String>,
    pub effective_thinking: Option<String>,
    pub added_tokens: u64,
    pub added_cost_usd: f64,
    pub needs_approval: bool,
    pub read: Option<FleetRead>,
}

/// Live read, status reporting, mailbox and cancellation access for one execution.
#[derive(Clone)]
pub struct FleetContext {
    pub(super) entry: AgentEntry,
    pub(super) generation: u64,
    pub(super) cancel: CancellationToken,
    pub(super) fleet: Weak<FleetInner>,
}

impl FleetContext {
    pub fn agent_id(&self) -> AgentId {
        self.entry.state.borrow().id
    }

    pub fn configuration(&self) -> AgentConfiguration {
        self.entry.state.borrow().prepared.config.clone()
    }

    pub fn revision(&self) -> u64 {
        self.entry.state.borrow().revision
    }

    pub fn task(&self) -> String {
        self.entry.state.borrow().request.task.clone()
    }

    pub fn cwd(&self) -> PathBuf {
        self.entry.state.borrow().cwd.clone()
    }

    pub fn worktree(&self) -> Option<PathBuf> {
        self.entry
            .state
            .borrow()
            .workspace
            .as_ref()
            .map(|worktree| IsolatedWorkspace::repo_root(worktree).to_owned())
    }

    pub fn is_pausing(&self) -> bool {
        self.entry.state.borrow().status == AgentStatus::Pausing
    }

    pub fn usage(&self) -> (u64, f64) {
        let state = self.entry.state.borrow();
        (state.tokens, state.cost)
    }

    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub fn handoff(&self) -> Option<HandoffSnapshot> {
        self.entry.state.borrow().handoff.clone()
    }

    pub async fn revision_changed(&self, revision: u64) {
        loop {
            let changed = self.entry.changed.notified();
            if self.revision() != revision || self.cancel.is_cancelled() {
                return;
            }
            tokio::select! {
                _ = changed => {},
                _ = self.cancel.cancelled() => return,
            }
        }
    }

    pub async fn next_message(&self) -> Option<FleetMessage> {
        loop {
            let changed = self.entry.changed.notified();
            let message = {
                let mut state = self.entry.state.borrow_mut();
                if state.generation != self.generation || self.cancel.is_cancelled() {
                    return None;
                }
                let message = state.mailbox.pop_front();
                if let Some(message) = &message {
                    state.message_hop = state.message_hop.max(message.hop);
                }
                message
            };
            if let Some(message) = message {
                if let Some(fleet) = self.fleet.upgrade() {
                    let _ = Fleet(fleet).flush_checkpoint();
                }
                return Some(message);
            }
            tokio::select! {
                _ = changed => {},
                _ = self.cancel.cancelled() => return None,
            }
        }
    }

    pub fn report(&self, progress: FleetProgress) -> Result<(), FleetError> {
        let mut state = self.entry.state.borrow_mut();
        let cost = state.cost + progress.added_cost_usd;
        if !cost.is_finite() || progress.added_cost_usd < 0.0 {
            return Err(FleetError::Invalid(
                "invalid reported agent cost".to_owned(),
            ));
        }
        if state.generation != self.generation
            || !matches!(
                state.status,
                AgentStatus::Running | AgentStatus::Pausing | AgentStatus::Cancelling
            )
        {
            return Err(FleetError::Invalid(
                "agent execution is no longer current".to_owned(),
            ));
        }
        state.current_tool = progress.current_tool;
        state.needs_approval = progress.needs_approval;
        if let Some(thinking) = progress.effective_thinking {
            state.effective_thinking = thinking;
        }
        state.tokens = state.tokens.saturating_add(progress.added_tokens);
        state.cost = cost;
        if let Some(read) = progress.read {
            state.read = read;
        }
        let config = &state.prepared.config;
        if state.stop.is_none()
            && (config.max_tokens.is_some_and(|limit| state.tokens > limit)
                || config.max_budget_usd.is_some_and(|limit| cost > limit))
        {
            state.stop = Some(StopRequest::Budget);
            state.cancel.cancel();
        }
        self.entry.changed.notify_waiters();
        Ok(())
    }
}
