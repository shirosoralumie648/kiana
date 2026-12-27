//! Live Work run controls and the execution state behind them.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::{RwLock, RwLockReadGuard, watch};

use kiana_agent_core::{agent::WeakAgent, types::AgentMessage};
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_session_core::work_protocol::commands::WorkCommand;
use tokio_util::sync::CancellationToken;

use crate::subagent::{
    RunId, WorkId,
    work_store::{DurableWorkStore, WorkHeader},
};
use crate::work_d0::ledger::{BeforeWorkPublish, DurableWorkLedgerV3, LedgerChange, LedgerRequest};
use crate::work_d0::{
    CommitError, ConversationId, WorkUid,
    control::{WorkControl, WorkControlChange},
};

use super::{WorkEngine, WorkEngineError, WorkEngineRecord};

#[derive(Clone, PartialEq, Eq, Hash)]
enum RuntimeWork {
    Legacy(WorkId),
    Current(WorkUid),
}

type RunKey = (String, RuntimeWork, RunId);
static RUN_CONTROLS: LazyLock<Mutex<HashMap<RunKey, Arc<RuntimeControl>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) struct RuntimeControl {
    cancel: CancellationToken,
    paused: watch::Sender<bool>,
    // A pause commit excludes actual dispatch, including the gap before the flag changes.
    dispatch: RwLock<()>,
    steering: Mutex<Steering>,
}

#[derive(Default)]
struct Steering {
    agent: Option<WeakAgent>,
    pending: Vec<AgentMessage>,
}

/// Keep the runtime registered while the host owns its Work Run.
pub struct WorkRuntime(RunKey, Arc<RuntimeControl>);

impl WorkRuntime {
    pub(crate) fn register(
        session: &str,
        work: WorkId,
        run: &RunId,
        cancel: CancellationToken,
    ) -> Option<Self> {
        Self::register_key(session, RuntimeWork::Legacy(work), run, cancel)
    }

    fn register_key(
        session: &str,
        work: RuntimeWork,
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
            paused: watch::channel(false).0,
            dispatch: RwLock::new(()),
            steering: Mutex::default(),
        });
        controls.insert(key.clone(), Arc::clone(&control));
        Some(Self(key, control))
    }

    /// Deliver steer requests to the worker as it begins model execution.
    pub fn attach_worker(&self, agent: WeakAgent) {
        self.1.attach_worker(agent);
    }

    /// Runners consult this at scheduling boundaries before starting more work.
    pub fn is_paused(&self) -> bool {
        *self.1.paused.borrow()
    }
}

impl Drop for WorkRuntime {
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
    pub(crate) async fn wait_for_dispatch(
        &self,
        signal: Option<&CancellationToken>,
    ) -> Option<RwLockReadGuard<'_, ()>> {
        let mut paused = self.paused.subscribe();
        let signal = signal.unwrap_or(&self.cancel);
        loop {
            let permit = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return None,
                _ = signal.cancelled() => return None,
                permit = self.dispatch.read() => permit,
            };
            if !*paused.borrow_and_update() {
                return Some(permit);
            }
            drop(permit);
            tokio::select! {
                _ = self.cancel.cancelled() => return None,
                _ = signal.cancelled() => return None,
                _ = paused.changed() => {}
            }
        }
    }

    pub(crate) fn find(session: &str, work: WorkId, run: &RunId) -> Option<Arc<Self>> {
        Self::find_key(session, RuntimeWork::Legacy(work), run)
    }

    fn find_key(session: &str, work: RuntimeWork, run: &RunId) -> Option<Arc<Self>> {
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
            .is_some_and(|agent| agent.with_state(|state| !state.pending_tool_calls.is_empty()))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl WorkEngine {
    /// Register an active UID-addressed Run with its cancellation and steering host.
    pub async fn register_run_runtime(
        &self,
        uid: &WorkUid,
        run: &RunId,
        cancel: CancellationToken,
    ) -> Result<WorkRuntime, WorkEngineError> {
        self.ensure_execution()?;
        let session_id = self.session.session_id();
        let record = self.status_uid(uid).await?;
        if self.session.session_id() != session_id
            || !record.is_writable_by(&session_id)
            || record
                .current
                .as_ref()
                .and_then(|work| work.active_run.as_ref())
                != Some(run)
        {
            return Err(WorkEngineError::State(
                "Work Run is no longer active in this session.".into(),
            ));
        }
        let control = &record
            .current
            .as_ref()
            .expect("active current Work")
            .control;
        let runtime =
            WorkRuntime::register_key(&session_id, RuntimeWork::Current(uid.clone()), run, cancel)
                .ok_or_else(|| {
                    WorkEngineError::State("Work Run already has a runtime attached.".into())
                })?;
        runtime.1.paused.send_replace(control.paused);
        if control.cancel_run.as_deref() == Some(run.0.as_str()) {
            runtime.1.cancel.cancel();
        }
        Ok(runtime)
    }

    /// Apply a control decision against the observed Work revision and ownership epoch.
    pub async fn apply_control(
        &self,
        work: &WorkHeader,
        change: WorkControlChange,
    ) -> Result<WorkHeader, CommitError> {
        self.apply_control_record(
            &WorkEngineRecord {
                uid: WorkUid(work.work_uid.clone()),
                current: None,
                legacy: Some(work.clone()),
            },
            change,
        )
        .await?
        .legacy
        .ok_or_else(|| CommitError::Storage("no updated legacy header".into()))
    }

    /// Commit against the caller's observed header, then deliver runtime controls.
    pub async fn apply_control_record(
        &self,
        work: &WorkEngineRecord,
        change: WorkControlChange,
    ) -> Result<WorkEngineRecord, CommitError> {
        self.ensure_execution()
            .map_err(|error| CommitError::InvalidTransition(error.to_string()))?;
        let command = change.command;
        if command == WorkCommand::AcceptanceProve {
            return Err(CommitError::InvalidChange(
                "use independent Work verification for acceptance proof".into(),
            ));
        }
        let store = self
            .ledger()
            .map_err(|error| CommitError::Storage(error.to_string()))?;
        let session_id = self.session.session_id();
        let runtime = work
            .current
            .as_ref()
            .and_then(|current| {
                let run = current.active_run.as_ref()?;
                RuntimeControl::find_key(&session_id, RuntimeWork::Current(work.uid.clone()), run)
            })
            .or_else(|| {
                work.legacy.as_ref().and_then(|legacy| {
                    let run = match &work.current {
                        Some(current) => current.active_run.as_ref(),
                        None => legacy.active_run().map(|run| &run.run_id),
                    }?;
                    RuntimeControl::find(&session_id, legacy.work_id, run)
                })
            });
        if command == WorkCommand::RunPause
            && runtime
                .as_ref()
                .is_some_and(|control| control.is_executing_tool())
        {
            return Err(CommitError::InvalidTransition(
                "a tool call is executing".into(),
            ));
        }
        let active = work.current.as_ref().map_or_else(
            || {
                work.legacy
                    .as_ref()
                    .is_some_and(|w| w.active_run().is_some())
            },
            |w| w.active_run.is_some(),
        );
        let scheduling = matches!(command, WorkCommand::RunPause | WorkCommand::RunResume);
        if (command == WorkCommand::RunSteer || (active && scheduling)) && runtime.is_none() {
            return Err(CommitError::InvalidTransition(
                "the Work Run is not attached to this host".into(),
            ));
        }
        let dispatch = if scheduling {
            runtime
                .as_ref()
                .map(|control| {
                    control.dispatch.try_write().map_err(|_| {
                        CommitError::InvalidTransition("a tool call is executing".into())
                    })
                })
                .transpose()?
        } else {
            None
        };
        let at_ms = change.at_ms;
        let steering = (command == WorkCommand::RunSteer)
            .then(|| {
                change.payload["text"]
                    .as_str()
                    .map(str::trim)
                    .map(str::to_owned)
            })
            .flatten();
        let written = self
            .commit_control_record(&store, &session_id, work, change)
            .await?;
        self.session.invalidate_work_control_scope();
        if let Some(runtime) = &runtime {
            if command == WorkCommand::RunCancel {
                runtime.cancel.cancel();
            } else if matches!(command, WorkCommand::RunPause | WorkCommand::RunResume) {
                runtime
                    .paused
                    .send_replace(command == WorkCommand::RunPause);
            } else if let Some(message) = steering {
                runtime.steer(message, at_ms);
            }
        }
        drop(dispatch);
        if command == WorkCommand::ContextRecompile
            && self
                .active_work_uid()
                .await
                .is_ok_and(|uid| uid.as_ref() == Some(&work.uid))
        {
            self.session.refresh_context();
        }
        if let Some(legacy) = written {
            return Ok(WorkEngineRecord {
                uid: work.uid.clone(),
                current: None,
                legacy: Some(legacy),
            });
        }
        self.status_uid(&work.uid)
            .await
            .map_err(|error| match error {
                WorkEngineError::Commit(error) => error,
                error => CommitError::Storage(error.to_string()),
            })
    }

    async fn commit_control_record(
        &self,
        store: &DurableWorkStore,
        session_id: &str,
        work: &WorkEngineRecord,
        change: WorkControlChange,
    ) -> Result<Option<WorkHeader>, CommitError> {
        let candidate_id = if change.command == WorkCommand::MemoryCandidatePromote {
            Some(
                change.payload["candidate_id"]
                    .as_str()
                    .map(str::trim)
                    .ok_or_else(|| CommitError::InvalidChange("candidate ID is required".into()))?
                    .to_owned(),
            )
        } else {
            None
        };
        let write_memory = |control: &WorkControl| {
            let candidate = candidate_id
                .as_ref()
                .and_then(|id| control.candidates.get(id))
                .ok_or_else(|| CommitError::InvalidChange("unknown memory candidate".into()))?;
            self.persist_reviewed_candidate(work, candidate)
        };
        let before_publish: Option<&BeforeWorkPublish<'_>> =
            candidate_id.as_ref().map(|_| &write_memory as _);
        if let Some(current) = &work.current {
            DurableWorkLedgerV3::new(store.root(), session_id)
                .commit_with(
                    current.revision,
                    LedgerChange::ApplyControl {
                        request: LedgerRequest {
                            work_uid: work.uid.clone(),
                            caller: ConversationId(session_id.into()),
                            expected: current.revision,
                        },
                        change: Box::new(change),
                    },
                    before_publish,
                )
                .await?;
            Ok(None)
        } else {
            let legacy = work
                .legacy
                .as_ref()
                .ok_or_else(|| CommitError::InvalidChange("missing Work header".into()))?;
            store
                .apply_control(session_id, legacy, change, before_publish)
                .await
                .map(Some)
        }
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    #[tokio::test]
    async fn pause_blocks_dispatch_until_resume_and_cancel_wakes_waiters() {
        let token = CancellationToken::new();
        let run = WorkRuntime::register(
            "dispatch-test",
            WorkId(4),
            &RunId::new("dispatch"),
            token.clone(),
        )
        .unwrap();
        run.1.paused.send_replace(true);
        let wait = run.1.wait_for_dispatch(None);
        tokio::pin!(wait);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut wait)
                .await
                .is_err()
        );
        run.1.paused.send_replace(false);
        let permit = wait.await.unwrap();
        assert!(run.1.dispatch.try_write().is_err());
        drop(permit);
        run.1.paused.send_replace(true);
        token.cancel();
        assert!(run.1.wait_for_dispatch(None).await.is_none());
    }
}
