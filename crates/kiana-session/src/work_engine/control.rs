use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use kiana_agent_core::{agent::WeakAgent, types::AgentMessage};
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_session_core::work_protocol::commands::WorkCommand;
use tokio_util::sync::CancellationToken;

use crate::subagent::{RunId, WorkId, work_store::WorkHeader};
use crate::work_d0::{CommitError, control::WorkControlChange};

use super::WorkEngine;

type RunKey = (String, WorkId, RunId);
static RUN_CONTROLS: LazyLock<Mutex<HashMap<RunKey, Arc<RuntimeControl>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) struct RuntimeControl {
    cancel: CancellationToken,
    steering: Mutex<Steering>,
}

#[derive(Default)]
struct Steering {
    agent: Option<WeakAgent>,
    pending: Vec<AgentMessage>,
}

pub(crate) struct RuntimeControlGuard(RunKey, Arc<RuntimeControl>);

impl RuntimeControlGuard {
    pub(crate) fn register(
        session: &str,
        work: WorkId,
        run: &RunId,
        cancel: CancellationToken,
    ) -> Option<Self> {
        let key = (session.to_owned(), work, run.clone());
        let mut controls = lock(&RUN_CONTROLS);
        if controls.contains_key(&key) {
            return None;
        }
        let control = Arc::new(RuntimeControl {
            cancel,
            steering: Mutex::default(),
        });
        controls.insert(key.clone(), Arc::clone(&control));
        Some(Self(key, control))
    }
}

impl Drop for RuntimeControlGuard {
    fn drop(&mut self) {
        let mut controls = lock(&RUN_CONTROLS);
        if controls
            .get(&self.0)
            .is_some_and(|control| Arc::ptr_eq(control, &self.1))
        {
            controls.remove(&self.0);
        }
    }
}

impl RuntimeControl {
    pub(crate) fn find(session: &str, work: WorkId, run: &RunId) -> Option<Arc<Self>> {
        lock(&RUN_CONTROLS)
            .get(&(session.to_owned(), work, run.clone()))
            .cloned()
    }

    pub(crate) fn attach_worker(&self, agent: WeakAgent) {
        let mut steering = lock(&self.steering);
        for message in steering.pending.drain(..) {
            agent.steer(message);
        }
        steering.agent = Some(agent);
    }

    fn steer(&self, text: String, timestamp: u64) {
        let mut steering = lock(&self.steering);
        let message = AgentMessage::Standard(Message::User(UserMessage {
            content: UserContent::Text(text),
            role: UserRole::User,
            timestamp: timestamp as i64,
        }));
        if let Some(agent) = steering
            .agent
            .as_ref()
            .filter(|agent| agent.upgrade().is_some())
        {
            agent.steer(message);
        } else {
            steering.pending.push(message);
        }
    }

    fn is_executing_tool(&self) -> bool {
        lock(&self.steering)
            .agent
            .as_ref()
            .and_then(WeakAgent::upgrade)
            .is_some_and(|agent| !agent.state().pending_tool_calls.is_empty())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl WorkEngine {
    /// Apply a control decision against the observed Work revision and ownership epoch.
    pub async fn apply_control(
        &self,
        work: &WorkHeader,
        change: WorkControlChange,
    ) -> Result<WorkHeader, CommitError> {
        self.ensure_execution()
            .map_err(|error| CommitError::InvalidTransition(error.to_string()))?;
        let command = change.command;
        let store = self
            .ledger()
            .map_err(|error| CommitError::Storage(error.to_string()))?;
        let session_id = self.session.session_id();
        let runtime = work
            .active_run()
            .and_then(|run| RuntimeControl::find(&session_id, work.work_id, &run.run_id));
        if command == WorkCommand::RunPause
            && runtime
                .as_ref()
                .is_some_and(|control| control.is_executing_tool())
        {
            return Err(CommitError::InvalidTransition(
                "a tool call is executing".into(),
            ));
        }
        if command == WorkCommand::RunSteer && runtime.is_none() {
            return Err(CommitError::InvalidTransition(
                "the Work Run is not attached to this host".into(),
            ));
        }
        let written = store.apply_control(&session_id, work, change).await?;
        self.session.invalidate_work_control_scope();
        if command == WorkCommand::ContextRecompile && self.active_work() == Some(work.work_id) {
            self.session.refresh_context();
        }
        if let Some(runtime) = runtime {
            if command == WorkCommand::RunCancel {
                runtime.cancel.cancel();
            } else if command == WorkCommand::RunSteer
                && let Some(message) = written.control.steering.clone()
            {
                runtime.steer(message, written.updated_at_ms);
            }
        }
        Ok(written)
    }
}
