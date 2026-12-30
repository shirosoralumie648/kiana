//! Execution context and host callbacks for one Fleet agent.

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

    /// Permanently close request admission for a terminal agent. Return the
    /// total committed amount only if every attempt (including retries and
    /// calls with no usage report) is accounted for. Repeated calls are safe.
    fn seal_request_budget(&self, _agent: AgentId) -> Option<f64> {
        None
    }

    /// Lower the ceiling for future attempts on an already running worker.
    /// Previously admitted requests retain their commitments.
    fn tighten_request_budget(&self, _agent: AgentId, _limit_usd: f64) {}

    /// Return a read-only metering snapshot, if the executor supports it.
    fn provider_activity(&self, _agent: AgentId) -> Option<super::ProviderActivity> {
        None
    }
}

impl Fleet {
    pub(crate) fn sealed_request_exposure(&self, agent: AgentId) -> Option<f64> {
        let entry = self.entry(agent).ok()?;
        let state = entry.state.borrow();
        // A restored agent may have made unreported calls in a different
        // process. Its original commitment remains in the durable Work ledger.
        if state.restored || !state.status.is_terminal() {
            return None;
        }
        drop(state);
        self.0.executor.seal_request_budget(agent)
    }
}

/// Changes reported by an agent executor since its last progress update.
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
    /// Returns the stable identifier of this agent.
    pub fn agent_id(&self) -> AgentId {
        self.entry.state.borrow().id
    }

    /// Returns the current effective agent configuration.
    pub fn configuration(&self) -> AgentConfiguration {
        self.entry.state.borrow().prepared.config.clone()
    }

    pub(super) fn workflow_read_only(&self) -> bool {
        self.entry.state.borrow().request.workflow_output.is_some()
    }

    pub(super) fn retry_workflow_output(&self, output: Option<&serde_json::Value>) -> bool {
        let mut state = self.entry.state.borrow_mut();
        if self.cancel.is_cancelled()
            || state.generation != self.generation
            || state.stop.is_some()
            || state
                .prepared
                .config
                .max_tokens
                .is_some_and(|limit| state.tokens >= limit)
            || state
                .prepared
                .config
                .max_budget_usd
                .is_some_and(|limit| state.cost >= limit)
            || (state.request.work_uid.is_some()
                && output.is_some_and(|value| value.get("change_request").is_some()))
        {
            return false;
        }
        let Some(retry) = state.request.workflow_output.as_mut() else {
            return false;
        };
        let valid = retry.schema.is_null()
            || kiana_ai::utils::validation::check_json_schema(
                &retry.schema,
                output.unwrap_or(&serde_json::Value::Null),
            );
        if valid || retry.remaining == 0 {
            return false;
        }
        retry.remaining -= 1;
        true
    }

    /// Returns the current configuration revision for this agent.
    pub fn revision(&self) -> u64 {
        self.entry.state.borrow().revision
    }

    /// Returns the task assigned at launch or handoff.
    pub fn task(&self) -> String {
        self.entry.state.borrow().request.task.clone()
    }

    pub(crate) fn batch_read_evidence(
        &self,
    ) -> Result<Option<std::sync::Arc<crate::fleet::batch_read::ReadEvidence>>, FleetError> {
        let state = self.entry.state.borrow();
        if !state.request.batch_read_required {
            return Ok(None);
        }
        state
            .request
            .batch_evidence
            .clone()
            .map(Some)
            .ok_or_else(|| {
                FleetError::Executor("batch read evidence unavailable after restore".into())
            })
    }

    /// Returns the working directory for tool execution.
    pub fn cwd(&self) -> PathBuf {
        self.entry.state.borrow().cwd.clone()
    }

    /// Returns the isolated worktree root if this agent was given one.
    pub fn worktree(&self) -> Option<PathBuf> {
        self.entry
            .state
            .borrow()
            .workspace
            .as_ref()
            .map(|worktree| IsolatedWorkspace::repo_root(worktree).to_owned())
    }

    /// Checks whether the current execution is draining for a pause.
    pub fn is_pausing(&self) -> bool {
        self.entry.state.borrow().status == AgentStatus::Pausing
    }

    /// Returns cumulative tokens and cost in US dollars.
    pub fn usage(&self) -> (u64, f64) {
        let state = self.entry.state.borrow();
        (state.tokens, state.cost)
    }

    /// Returns the cancellation token for this execution generation.
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Returns predecessor context when this agent continues a handoff.
    pub fn handoff(&self) -> Option<HandoffSnapshot> {
        self.entry.state.borrow().handoff.clone()
    }

    /// Waits until configuration changes or this execution is cancelled.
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

    /// Waits for the next queued message or for the execution to stop.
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

    /// Records progress for the current execution generation.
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
        let event = super::FleetEvent::ProgressUpdated {
            agent_id: state.id,
            current_tool: state.current_tool.clone(),
            tokens: state.tokens,
            cost_usd: state.cost,
            needs_approval: state.needs_approval || state.pending_patch.is_some(),
        };
        drop(state);
        self.entry.changed.notify_waiters();
        if let Some(fleet) = self.fleet.upgrade() {
            Fleet(fleet).emit(event);
        }
        Ok(())
    }
}
