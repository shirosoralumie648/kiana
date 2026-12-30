//! `BackgroundTaskManager` 的收尾策略入口：策略保存、启动拦截、摘要与停止。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use kiana_ai::http::{DispatchReceipt, HttpError, ModelDispatch};
use tokio_util::sync::CancellationToken;

use super::attempts::ModelAttempts;

use super::{
    CloseoutChoice, CloseoutPolicy, CloseoutScope, CloseoutSummary, SessionCloseout,
    build_closeout_summary, closeout_blocks_launch, infer_record_charge_source, now_millis,
};
use crate::background::{BackgroundTaskError, BackgroundTaskManager, ChargeSource};

#[derive(Default)]
pub(crate) struct CloseoutRegistry {
    sessions: HashMap<String, (u64, SessionCloseout)>,
    tasks: HashMap<String, TaskGrant>,
    next_generation: u64,
    tests_and_builds: HashSet<String>,
    attempts: Arc<Mutex<ModelAttempts>>,
}

#[derive(Debug, Clone)]
pub(crate) struct TaskGrant {
    session_id: String,
    turn_id: String,
    source: ChargeSource,
    state: Arc<Mutex<Option<(u64, SessionCloseout)>>>,
    task_id: String,
    pub(crate) cancel: CancellationToken,
    control: Arc<Mutex<()>>,
    attempts: Arc<Mutex<ModelAttempts>>,
}

impl TaskGrant {
    pub(crate) fn admit(&self) -> Result<(), BackgroundTaskError> {
        if self.cancel.is_cancelled() {
            return Err(BackgroundTaskError::CloseoutBlocked {
                reason: "后台任务已取消".to_string(),
            });
        }
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(reason) =
            closeout_blocks_launch(state.as_ref().map(|(_, s)| s), self.source, now_millis())
        {
            return Err(BackgroundTaskError::CloseoutBlocked { reason });
        }
        Ok(())
    }
}

impl ModelDispatch for TaskGrant {
    fn submit(&self, start: &mut dyn FnMut()) -> Result<DispatchReceipt, HttpError> {
        let _control = self
            .control
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if self.cancel.is_cancelled() {
            return Err(HttpError::model_blocked("后台任务已取消"));
        }
        let now = now_millis();
        if let Some(reason) =
            closeout_blocks_launch(state.as_ref().map(|(_, s)| s), self.source, now)
        {
            return Err(HttpError::model_blocked(reason));
        }
        let receipt = ModelAttempts::start(
            self.attempts.clone(),
            self.task_id.clone(),
            now,
            self.source,
        );
        start();
        Ok(receipt)
    }
}

tokio::task_local! { static TASK_GRANT: TaskGrant; }

pub(crate) fn current_task_grant() -> Option<TaskGrant> {
    TASK_GRANT.try_with(Clone::clone).ok()
}

pub(crate) async fn with_task_grant<F: std::future::Future>(
    grant: TaskGrant,
    work: F,
) -> F::Output {
    TASK_GRANT.scope(grant, work).await
}

impl BackgroundTaskManager {
    pub(crate) fn mark_test_or_build(&self, id: &str) {
        self.inner
            .closeout
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tests_and_builds
            .insert(id.to_owned());
    }

    /// Recorded only by the executing shell tool, never inferred from a persisted preview.
    pub fn is_test_or_build(&self, id: &str) -> bool {
        self.inner
            .closeout
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tests_and_builds
            .contains(id)
    }

    pub(crate) fn continue_task(
        &self,
        session_id: &str,
        task_id: &str,
        expires_at_ms: u64,
    ) -> Result<(), BackgroundTaskError> {
        self.set_task_choice(
            session_id,
            task_id,
            CloseoutChoice::new(CloseoutPolicy::Continue).with_expires_at_ms(expires_at_ms),
        )
    }

    pub(crate) fn finish_task_calls(
        &self,
        session_id: &str,
        task_id: &str,
    ) -> Result<(), BackgroundTaskError> {
        self.set_task_choice(
            session_id,
            task_id,
            CloseoutChoice::new(CloseoutPolicy::FinishStarted),
        )
    }

    fn set_task_choice(
        &self,
        session_id: &str,
        task_id: &str,
        choice: CloseoutChoice,
    ) -> Result<(), BackgroundTaskError> {
        let _control = self
            .inner
            .closeout_control
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let grant = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .get(task_id)
            .filter(|grant| grant.session_id == session_id)
            .cloned()
            .ok_or_else(|| BackgroundTaskError::TaskNotFound(task_id.to_string()))?;
        if grant.cancel.is_cancelled() {
            return Err(BackgroundTaskError::CloseoutBlocked {
                reason: "后台任务已取消".to_string(),
            });
        }
        let mut task_state = grant.state.lock().unwrap_or_else(|p| p.into_inner());
        let generation = task_state
            .as_ref()
            .map(|(generation, _)| *generation)
            .ok_or_else(|| BackgroundTaskError::CloseoutBlocked {
                reason: "任务尚未进入收尾".to_string(),
            })?;
        *task_state = Some((
            generation,
            SessionCloseout::from_choice(choice, now_millis()),
        ));
        Ok(())
    }

    fn task_permissions(&self, session_id: &str) -> Vec<String> {
        let grants: Vec<_> = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .iter()
            .filter(|(_, grant)| grant.session_id == session_id)
            .map(|(id, grant)| (id.clone(), grant.clone()))
            .collect();
        let mut notices: Vec<_> = grants
            .into_iter()
            .filter_map(|(id, grant)| {
                let state = grant.state.lock().unwrap_or_else(|p| p.into_inner());
                state.as_ref().map(|(_, state)| {
                    format!("任务 {id}：{}", state.permission().describe(now_millis()))
                })
            })
            .collect();
        notices.sort();
        notices
    }
    pub(crate) fn has_registered_tasks(&self, session_id: &str) -> bool {
        self.inner
            .closeout
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .values()
            .any(|task| task.session_id == session_id)
    }
    pub(crate) fn register_grant(
        &self,
        task_id: &str,
        session_id: &str,
        turn_id: &str,
        source: ChargeSource,
        cancel: CancellationToken,
    ) -> Result<TaskGrant, BackgroundTaskError> {
        let mut registry = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let state = registry.sessions.get(session_id).cloned();
        if let Some(reason) =
            closeout_blocks_launch(state.as_ref().map(|(_, s)| s), source, now_millis())
        {
            return Err(BackgroundTaskError::CloseoutBlocked { reason });
        }
        let grant = TaskGrant {
            session_id: session_id.to_string(),
            turn_id: turn_id.to_string(),
            source,
            state: Arc::new(Mutex::new(state)),
            task_id: task_id.to_string(),
            cancel,
            control: self.inner.closeout_control.clone(),
            attempts: registry.attempts.clone(),
        };
        registry.tasks.insert(task_id.to_string(), grant.clone());
        Ok(grant)
    }

    pub(crate) fn forget_grant(&self, task_id: &str) {
        let _control = self
            .inner
            .closeout_control
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(grant) = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .remove(task_id)
        {
            grant.cancel.cancel();
        }
    }
    /// 检查当前会话的收尾策略是否允许启动该扣费来源的后台任务。
    ///
    /// `LocalOnly` 永不拦截；没有收尾记录时按正常对话放行。
    pub fn admit_launch(
        &self,
        parent_session_id: &str,
        source: ChargeSource,
        now_ms: u64,
    ) -> Result<(), BackgroundTaskError> {
        let closeout = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .sessions
            .get(parent_session_id)
            .map(|(_, state)| state.clone());
        if let Some(reason) = closeout_blocks_launch(closeout.as_ref(), source, now_ms) {
            return Err(BackgroundTaskError::CloseoutBlocked { reason });
        }
        Ok(())
    }

    /// 查询某个后台任务的扣费来源。
    pub fn charge_source_for_task(&self, task_id: &str) -> Option<ChargeSource> {
        self.inner
            .charge_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(task_id)
            .copied()
    }

    /// 主轮正常结束后进入收尾待选择状态：不取消已有任务，但拦住新的付费调用。
    pub async fn begin_closeout(
        self: &Arc<Self>,
        scope: CloseoutScope,
    ) -> Result<CloseoutSummary, BackgroundTaskError> {
        let session_id = scope.parent_session_id().to_string();
        {
            let _control = self
                .inner
                .closeout_control
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut registry = self
                .inner
                .closeout
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            registry.next_generation = registry.next_generation.saturating_add(1);
            let generation = registry.next_generation;
            let state = SessionCloseout::awaiting_choice(now_millis());
            registry
                .sessions
                .insert(session_id.clone(), (generation, state.clone()));
            let grants: Vec<_> = registry.tasks.values().cloned().collect();
            drop(registry);
            for grant in &grants {
                if grant.session_id == session_id
                    && scope
                        .parent_turn_id()
                        .is_none_or(|turn| turn == grant.turn_id)
                {
                    let mut task_state = grant.state.lock().unwrap_or_else(|p| p.into_inner());
                    if task_state.is_none() {
                        *task_state = Some((generation, state.clone()));
                    }
                }
            }
        }
        self.closeout_summary(scope).await
    }

    /// 应用用户选择的收尾策略。
    ///
    /// `Stop` 只取消可能产生费用的运行中任务；普通本地预览服务保留到显式取消。
    pub async fn apply_closeout(
        self: &Arc<Self>,
        parent_session_id: &str,
        choice: CloseoutChoice,
    ) -> Result<CloseoutSummary, BackgroundTaskError> {
        if choice.remaining_budget_usd.is_some() {
            return Err(BackgroundTaskError::CloseoutBlocked {
                reason: "未连接实时额度账本，不能把固定数字作为剩余额度授权".to_string(),
            });
        }
        let now = now_millis();
        let policy = choice.policy;
        {
            let _control = self
                .inner
                .closeout_control
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut registry = self
                .inner
                .closeout
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let generation = registry
                .sessions
                .get(parent_session_id)
                .map(|(generation, _)| *generation)
                .unwrap_or_else(|| {
                    registry.next_generation = registry.next_generation.saturating_add(1);
                    registry.next_generation
                });
            let state = SessionCloseout::from_choice(choice, now);
            registry
                .sessions
                .insert(parent_session_id.to_string(), (generation, state.clone()));
            let grants: Vec<_> = registry.tasks.values().cloned().collect();
            drop(registry);
            for grant in &grants {
                if grant.session_id != parent_session_id {
                    continue;
                }
                let mut task_state = grant.state.lock().unwrap_or_else(|p| p.into_inner());
                if policy == CloseoutPolicy::Stop
                    || task_state.as_ref().is_none_or(|(id, _)| *id == generation)
                {
                    *task_state = Some((generation, state.clone()));
                }
            }
        }
        if policy == CloseoutPolicy::Stop {
            let records = self.list(parent_session_id).await?;
            for record in records {
                if record.status.is_terminal() {
                    continue;
                }
                let source = self
                    .charge_source_for_task(&record.task_id)
                    .unwrap_or_else(|| infer_record_charge_source(&record));
                let preview = source == ChargeSource::Unknown
                    && record.tool == "bash"
                    && record
                        .description
                        .as_deref()
                        .is_some_and(super::looks_like_preview);
                if source.may_incur_charges() && !preview {
                    self.cancel(&record.task_id).await?;
                }
            }
        }
        self.closeout_summary(CloseoutScope::Session {
            parent_session_id: parent_session_id.to_string(),
        })
        .await
    }

    /// 只读生成当前收尾摘要（不改变策略）。
    pub async fn closeout_summary(
        &self,
        scope: CloseoutScope,
    ) -> Result<CloseoutSummary, BackgroundTaskError> {
        let records = self.list(scope.parent_session_id()).await?;
        let charge_sources = self
            .inner
            .charge_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let closeout = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .sessions
            .get(scope.parent_session_id())
            .map(|(_, state)| state.clone());
        let estimated_costs = HashMap::new();
        let mut summary = build_closeout_summary(
            &scope,
            &records,
            &charge_sources,
            closeout.as_ref(),
            &estimated_costs,
            now_millis(),
        );
        for permission in self.task_permissions(scope.parent_session_id()) {
            summary.notice.push_str(&format!("{permission}\n"));
        }
        let attempts = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .attempts
            .clone();
        let attempts = attempts.lock().unwrap_or_else(|p| p.into_inner());
        for record in records.iter().filter(|record| scope.matches(record)) {
            attempts.describe(&record.task_id, &mut summary.notice);
        }
        Ok(summary)
    }

    /// 新一轮开始或用户继续对话时清除收尾策略，恢复允许新的付费调用。
    pub fn clear_closeout(&self, parent_session_id: &str) {
        let _control = self
            .inner
            .closeout_control
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.inner
            .closeout
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .sessions
            .remove(parent_session_id);
    }
}
