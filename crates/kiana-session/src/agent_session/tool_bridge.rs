//! 管理 Bash 取消登记，并把自定义工具与 Task 委派桥接到会话线程。
//! 会话门面和工具安装逻辑使用这些执行桥。

use std::future::Future;

use super::*;
use tokio_util::sync::CancellationToken;

use crate::subagent::task_tool::{
    ChannelWorkEventSink, TASK_INTERRUPT_TOOL_NAME, TASK_RESUME_TOOL_NAME, TASK_SEND_TOOL_NAME,
    TASK_TOOL_NAME, TASK_WAIT_TOOL_NAME, TaskControl, TaskDelegator, TaskHandle, TaskOutcome,
    TaskRequest, TaskSendMode, run_delegation_with_options, tool_error,
};
use crate::subagent::work_store::WorkHeader;
use crate::subagent::{RunId, WorkEvent, WorkEventKind, WorkEventSink, WorkId, WorkOptions};
use kiana_agent_core::types::{AgentToolError, BoxFuture};
use tokio::sync::{mpsc, watch};

/// `execute_bash` 的 `bash_abort` 条目守卫：future 在任意 await 点被取消/丢弃时
/// 也要注销，否则 `is_bash_running()` 永远为真、`abort_bash` 一直取消死 token。
pub(super) struct BashAbortRegistration {
    pub(super) core: Arc<Core>,
    pub(super) bash_id: u64,
}

impl Drop for BashAbortRegistration {
    fn drop(&mut self) {
        lock(&self.core.bash_abort).retain(|(id, _)| *id != self.bash_id);
    }
}

/// 扩展 / SDK 工具的执行桥：把执行送回会话线程的常驻 `LocalSet`。
///
/// `Agent::begin_run` 用 `tokio::spawn` 驱动模型循环，任务不带 `LocalSet` 上下文；
/// 扩展工具的 JavaScript 回调内部使用 `spawn_local`，直接在 agent 任务里执行会 panic
/// （`spawn_local called from outside of a task::LocalSet`）。会话线程同时也是扩展
/// 引擎所在线程，因此桥回会话 `LocalSet` 是唯一安全的位置。
///
/// task-local 不跨 `spawn_local` 传播：派生点必须捕获子代理的 cwd 覆盖与嵌套工具
/// 作用域，并在桥内部重新安装。否则 `ctx.executeTool` 会退回父会话工具表，绕过
/// SEC-01 的子代理授权边界。
struct SessionThreadToolExecute {
    inner: Arc<dyn kiana_agent_core::types::AgentToolExecute>,
}

impl kiana_agent_core::types::AgentToolExecute for SessionThreadToolExecute {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: kiana_ai::types::JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> kiana_agent_core::types::BoxFuture<
        'a,
        Result<
            kiana_agent_core::types::AgentToolResult<kiana_ai::types::JsonValue>,
            kiana_agent_core::types::AgentToolError,
        >,
    > {
        let inner = Arc::clone(&self.inner);
        let tool_call_id = tool_call_id.to_string();
        let signal = signal.cloned();
        Box::pin(async move {
            // 作用域必须在 future 被 poll 时读取：调用方通常先构造 future、再用
            // `with_nested_tool_scope` 包住它；在这里过早捕获只会拿到 None，嵌套调用
            // 就会退回父会话工具表。
            let cwd = kiana_extensions::current_cwd_override();
            let nested_scope = kiana_extensions::current_nested_tool_scope();
            let dispatch = async move {
                // `execute()` 必须在作用域内**构造并轮询**：部分实现会在返回 future
                // 之前同步读取 cwd/scope，先构造再包作用域会让它们看到 None。
                let run = async move {
                    inner
                        .execute(&tool_call_id, params, signal.as_ref(), on_update)
                        .await
                };
                let run = kiana_extensions::with_optional_nested_tool_scope(nested_scope, run);
                match cwd {
                    Some(cwd) => kiana_extensions::with_cwd_override(cwd, run).await,
                    None => run.await,
                }
            };
            match dispatch_local_abortable(dispatch).await {
                Some(result) => result,
                None => Err(kiana_agent_core::types::AgentToolError {
                    message: "the session LocalSet is not running; cannot execute the custom tool"
                        .to_string(),
                    name: Some("SessionThreadToolError".to_string()),
                    stack: None,
                }),
            }
        })
    }
}

pub(super) fn bridge_custom_tool_execute(
    mut tool: kiana_agent_core::types::AgentTool,
) -> kiana_agent_core::types::AgentTool {
    let inner = tool.execute.clone();
    tool.execute = Arc::new(SessionThreadToolExecute { inner });
    tool
}

/// Bridges Send tool calls to the session LocalSet.
pub(super) struct SessionTaskDelegator {
    pub(super) core: std::sync::Weak<Core>,
    pub(super) resource_loader_id: usize,
    pub(super) events: Arc<TaskEvents>,
}

type RunKey = (String, WorkId, RunId);

#[derive(Default)]
pub(super) struct TaskEvents {
    observers: Mutex<Vec<ChannelWorkEventSink>>,
    active: Mutex<HashMap<RunKey, ActiveTaskRun>>,
    changed: watch::Sender<()>,
}

#[derive(Clone)]
struct ActiveTaskRun {
    cancel: CancellationToken,
    terminal: Arc<Mutex<Option<String>>>,
    agent: Arc<Mutex<Option<kiana_agent_core::agent::WeakAgent>>>,
}

/// The sink lives as long as the run owns its WorkOptions.
struct RunEventSink {
    events: Arc<TaskEvents>,
    session_id: String,
    run: ActiveTaskRun,
    active_key: Mutex<Option<RunKey>>,
}

impl WorkEventSink for RunEventSink {
    fn emit(&self, event: &WorkEvent) {
        if matches!(event.event, WorkEventKind::Created)
            && let Some(run_id) = &event.run_id
        {
            let key = (self.session_id.clone(), event.work_id, run_id.clone());
            lock(&self.events.active).insert(key.clone(), self.run.clone());
            *lock(&self.active_key) = Some(key);
        }
        if let WorkEventKind::Terminal { status } = &event.event {
            *lock(&self.run.terminal) = Some(status.clone());
            self.remove_active();
        }
        lock(&self.events.observers).retain(|observer| observer.send(event));
        self.events.changed.send_replace(());
    }

    fn attach_worker_agent(&self, agent: kiana_agent_core::agent::WeakAgent) {
        *lock(&self.run.agent) = Some(agent);
        self.events.changed.send_replace(());
    }
}

impl RunEventSink {
    fn remove_active(&self) {
        if let Some(key) = lock(&self.active_key).take() {
            lock(&self.events.active).remove(&key);
        }
    }
}

impl Drop for RunEventSink {
    fn drop(&mut self) {
        self.remove_active();
        self.events.changed.send_replace(());
    }
}

impl TaskEvents {
    fn sink(
        self: &Arc<Self>,
        session_id: String,
        cancel: CancellationToken,
    ) -> Arc<dyn WorkEventSink> {
        Arc::new(RunEventSink {
            events: Arc::clone(self),
            session_id,
            run: ActiveTaskRun {
                cancel,
                terminal: Arc::default(),
                agent: Arc::default(),
            },
            active_key: Mutex::new(None),
        })
    }
}

impl SessionTaskDelegator {
    fn dispatch<F, Fut>(&self, run: F) -> BoxFuture<'static, Result<TaskOutcome, AgentToolError>>
    where
        F: FnOnce(AgentSession, Arc<TaskEvents>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<TaskOutcome, AgentToolError>> + 'static,
    {
        let core = self.core.clone();
        let resource_loader_id = self.resource_loader_id;
        let events = Arc::clone(&self.events);
        Box::pin(async move {
            run_on_session_thread(async move {
                let core = core
                    .upgrade()
                    .ok_or_else(|| tool_error("the parent session has been dropped"))?;
                let session = AgentSession {
                    core,
                    resource_loader_id,
                };
                run(session, events).await
            })
            .await
            .ok_or_else(|| tool_error("the session LocalSet is not running"))?
        })
    }
}

impl TaskDelegator for SessionTaskDelegator {
    fn delegate(
        &self,
        request: TaskRequest,
        cancel: Option<CancellationToken>,
    ) -> BoxFuture<'static, Result<TaskOutcome, AgentToolError>> {
        self.dispatch(|session, events| async move {
            session.check_task_tool_access(TASK_TOOL_NAME)?;
            session.check_task_launch()?;
            let token = cancel.unwrap_or_default().child_token();
            let options = WorkOptions::default()
                .with_event_sink(events.sink(session.session_id(), token.clone()));
            run_delegation_with_options(&session, request, Some(token), options).await
        })
    }

    fn control(
        &self,
        handle: TaskHandle,
        operation: TaskControl,
        cancel: Option<CancellationToken>,
    ) -> BoxFuture<'static, Result<TaskOutcome, AgentToolError>> {
        self.dispatch(|session, events| async move {
            session
                .control_task(&events, handle, operation, cancel.unwrap_or_default())
                .await
        })
    }

    fn subscribe_work_events(&self) -> Option<mpsc::UnboundedReceiver<WorkEvent>> {
        let (sink, receiver) = ChannelWorkEventSink::channel();
        lock(&self.events.observers).push(sink);
        Some(receiver)
    }
}

struct TaskTarget {
    generation: u32,
    terminal: Option<&'static str>,
    background_id: Option<String>,
    live: Option<ActiveTaskRun>,
    work: Option<WorkHeader>,
}

impl AgentSession {
    /// Subscribe the host to Work events emitted by this session's task tools.
    pub fn subscribe_task_work_events(&self) -> Option<mpsc::UnboundedReceiver<WorkEvent>> {
        lock(&self.core.task_delegator)
            .as_ref()?
            .subscribe_work_events()
    }

    fn check_task_tool_access(&self, tool: &str) -> Result<(), AgentToolError> {
        if !self.core.is_allowed_tool(tool) {
            return Err(tool_error(format!("task_tool_access_denied: {tool}")));
        }
        Ok(())
    }

    fn check_task_launch(&self) -> Result<(), AgentToolError> {
        if let Some(reason) = self.execution_refusal() {
            return Err(tool_error(format!("execution_refused: {reason}")));
        }
        // Session agent budgets do not cover usage from an independent worker.
        // Reject bounded launches until a host reservation can account for both.
        if let Some(budget) = self.core.agent.budget()
            && lock(&budget).config().is_enabled()
        {
            return Err(tool_error(
                "worker_budget_unavailable: the session budget cannot reserve delegated usage",
            ));
        }
        Ok(())
    }

    async fn control_task(
        &self,
        events: &Arc<TaskEvents>,
        handle: TaskHandle,
        operation: TaskControl,
        cancel: CancellationToken,
    ) -> Result<TaskOutcome, AgentToolError> {
        self.check_task_tool_access(match &operation {
            TaskControl::Send { .. } => TASK_SEND_TOOL_NAME,
            TaskControl::Wait { .. } => TASK_WAIT_TOOL_NAME,
            TaskControl::Interrupt => TASK_INTERRUPT_TOOL_NAME,
            TaskControl::Resume { .. } => TASK_RESUME_TOOL_NAME,
        })?;
        if self
            .active_work()
            .is_some_and(|work_id| work_id != handle.work_id)
        {
            return Err(tool_error(
                "task_handle_cross_work: the handle is outside the active Work",
            ));
        }
        let session_id = self.session_id();
        // Subscribe before any ledger reads, including the first handle lookup.
        let mut updates = events.changed.subscribe();
        let target = self.task_target(events, &session_id, &handle).await?;
        if let TaskControl::Wait { timeout } = operation {
            let deadline = tokio::time::Instant::now()
                .checked_add(timeout)
                .ok_or_else(|| tool_error("timeout_ms exceeds the runtime clock range"))?;
            let mut target = target;
            loop {
                let emitted_terminal = target
                    .live
                    .as_ref()
                    .and_then(|run| lock(&run.terminal).clone());
                if let Some(status) = target.terminal.or(emitted_terminal.as_deref()) {
                    return Ok(task_control_outcome(
                        &handle,
                        target.generation,
                        "terminal",
                        Some(status),
                    ));
                }
                if cancel.is_cancelled() {
                    return Ok(task_control_outcome(
                        &handle,
                        target.generation,
                        "cancelled",
                        None,
                    ));
                }
                if tokio::time::Instant::now() >= deadline {
                    return Ok(task_control_outcome(
                        &handle,
                        target.generation,
                        "timed_out",
                        None,
                    ));
                }
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        return Ok(task_control_outcome(&handle, target.generation, "cancelled", None));
                    }
                    _ = tokio::time::sleep_until(deadline) => {}
                    _ = updates.changed() => {}
                    // Host-started and pre-begin attempts can update the journal without
                    // the task tool's WorkEventSink.
                    _ = tokio::time::sleep(std::time::Duration::from_millis(100)),
                        if target.live.is_none() => {}
                }
                if target
                    .live
                    .as_ref()
                    .is_some_and(|run| lock(&run.terminal).is_some())
                {
                    // Hold this run's signal even after its active registry entry is removed.
                    continue;
                }
                target = self.task_target(events, &session_id, &handle).await?;
            }
        }
        if cancel.is_cancelled() {
            return Err(tool_error("task_control_cancelled"));
        }
        match operation {
            TaskControl::Send { mode, message } => {
                if target.terminal.is_some() {
                    return Err(tool_error(
                        "task_is_terminal: the run cannot receive messages",
                    ));
                }
                let Some(agent) = target
                    .live
                    .as_ref()
                    .and_then(|run| lock(&run.agent).clone())
                    .and_then(|weak| weak.upgrade())
                else {
                    return Err(tool_error(
                        "task_send_unavailable: the worker has no attached message queue",
                    ));
                };
                let user_message = AgentMessage::Standard(Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Text(message),
                    timestamp: now_ms(),
                }));
                let status = match mode {
                    TaskSendMode::Steer => {
                        agent.steer(user_message);
                        "steered"
                    }
                    TaskSendMode::FollowUp => {
                        agent.follow_up(user_message);
                        "followed_up"
                    }
                };
                Ok(task_control_outcome(
                    &handle,
                    target.generation,
                    status,
                    None,
                ))
            }
            TaskControl::Interrupt => {
                if self.execution_refusal().is_some() {
                    return Err(tool_error("execution_refused: the session is read-only"));
                }
                if let Some(status) = target.terminal {
                    return Ok(task_control_outcome(
                        &handle,
                        target.generation,
                        "terminal",
                        Some(status),
                    ));
                }
                if let Some(run) = target.live {
                    run.cancel.cancel();
                } else if let Some(task_id) = target.background_id {
                    if !self
                        .cancel_background_task(&task_id)
                        .await
                        .map_err(task_store_error)?
                    {
                        let target = self.task_target(events, &session_id, &handle).await?;
                        if let Some(status) = target.terminal {
                            return Ok(task_control_outcome(
                                &handle,
                                target.generation,
                                "terminal",
                                Some(status),
                            ));
                        }
                        return Err(tool_error(
                            "task_not_active: the run has no local execution slot",
                        ));
                    }
                } else {
                    return Err(tool_error(
                        "task_not_active: the run has no local execution slot",
                    ));
                }
                self.cleanup_task_approvals(&handle)?;
                Ok(task_control_outcome(
                    &handle,
                    target.generation,
                    "interrupted",
                    None,
                ))
            }
            TaskControl::Resume { prompt } => {
                self.check_task_launch()?;
                let work = target
                    .work
                    .ok_or_else(|| tool_error("task_resume_requires_work_store"))?;
                if work.state.is_final() {
                    return Err(tool_error("task_resume_not_resumable: Work is closed"));
                }
                let continuation = cancel.child_token();
                let outcome = self
                    .resume_work_with_options(
                        handle.work_id,
                        prompt,
                        Some(continuation.clone()),
                        WorkOptions::default()
                            .with_event_sink(events.sink(session_id, continuation)),
                    )
                    .await
                    .map_err(|error| tool_error(format!("task_resume_rejected: {error}")))?;
                let details = serde_json::json!({
                    "workId": outcome.request.work_id,
                    "runId": outcome.request.run_id,
                    "generation": target.generation.saturating_add(1),
                    "attempt": target.generation.saturating_add(1),
                    "status": outcome.result.terminal.status(),
                    "terminal": outcome.result.terminal,
                    "storeError": outcome.store_error,
                });
                Ok(TaskOutcome {
                    content: format!("task resumed as {}", outcome.request.run_id.0),
                    details,
                    is_error: outcome.store_error.is_some()
                        || !matches!(
                            outcome.result.terminal,
                            crate::subagent::WorkTerminal::Success { .. }
                        ),
                })
            }
            TaskControl::Wait { .. } => unreachable!("wait handled above"),
        }
    }

    async fn task_target(
        &self,
        events: &TaskEvents,
        session_id: &str,
        handle: &TaskHandle,
    ) -> Result<TaskTarget, AgentToolError> {
        if self.session_id() != session_id {
            return Err(tool_error(
                "task_handle_cross_domain: the conversation changed",
            ));
        }
        let live = lock(&events.active)
            .get(&(
                session_id.to_string(),
                handle.work_id,
                handle.run_id.clone(),
            ))
            .cloned();
        let work = match self.durable_work_store() {
            Some(store) => store
                .load_work(session_id, handle.work_id)
                .await
                .map_err(task_store_error)?,
            None => None,
        };
        if let Some(work) = &work
            && !work.is_writable_by(session_id)
        {
            return Err(tool_error(
                "task_handle_cross_domain: Work is owned by another conversation",
            ));
        }
        if let Some(record) = work.as_ref().and_then(WorkHeader::tip_run)
            && record.run_id == handle.run_id
        {
            if record.parent_session_id != session_id {
                return Err(tool_error(
                    "task_handle_cross_domain: run belongs to another conversation",
                ));
            }
            return check_generation(
                handle,
                TaskTarget {
                    generation: record.attempts,
                    terminal: record
                        .terminal_result()
                        .map(|result| result.terminal.status())
                        .or_else(|| {
                            work.as_ref()
                                .filter(|work| work.state.is_final())
                                .map(|work| work.state.as_str())
                        }),
                    background_id: record.background_task_id.clone(),
                    live,
                    work,
                },
            );
        }
        if let Some(manager) = self.background_task_manager()
            && !work
                .as_ref()
                .is_some_and(|work| work.active_run().is_some() || work.state.is_final())
            && let Some(task) = manager
                .list(session_id)
                .await
                .map_err(task_store_error)?
                .into_iter()
                .find(|task| {
                    task.work_backed
                        && task.parent_session_id == session_id
                        && task.work_id == Some(handle.work_id.0)
                        && task.run_id.as_deref() == Some(handle.run_id.0.as_str())
                })
            && !work
                .as_ref()
                .is_some_and(|work| work.runs.contains_key(&handle.run_id.0))
        {
            // The durable background journal can publish a handle before Work begins.
            return check_generation(
                handle,
                TaskTarget {
                    generation: task.attempts,
                    terminal: task.is_terminal().then(|| task.status.as_str()),
                    background_id: Some(task.task_id),
                    live,
                    work: None,
                },
            );
        }
        if work.is_none() && self.durable_work_store().is_none() && live.is_some() {
            return check_generation(
                handle,
                TaskTarget {
                    generation: 1,
                    terminal: None,
                    background_id: None,
                    live,
                    work: None,
                },
            );
        }
        Err(tool_error(
            "task_handle_stale_or_unknown: work_id and run_id do not identify the current run",
        ))
    }

    fn cleanup_task_approvals(&self, handle: &TaskHandle) -> Result<(), AgentToolError> {
        use crate::approval_broker::{
            APPROVAL_DECISION_CUSTOM_TYPE, ApprovalDecisionKind, ApprovalDecisionRecord,
            ApprovalStatus, decision_data, fold_approvals, now_ms,
        };

        let now = now_ms();
        let broker = self.approval_broker();
        for view in fold_approvals(&self.core.branch(), now) {
            if view.status != ApprovalStatus::Pending
                || view.record.work_id != handle.work_id.0
                || view.record.run_id != handle.run_id.0
            {
                continue;
            }
            let approval_id = view.record.approval_id;
            let decision = ApprovalDecisionRecord {
                approval_id: approval_id.clone(),
                decision: ApprovalDecisionKind::Denied,
                decided_by: "task_interrupt".to_string(),
                decided_at_ms: now,
                reason: Some("task interrupted".to_string()),
            };
            // Close the approval while leaving the terminal Work write to its cancellation path.
            self.with_session_manager_mut(|manager| {
                manager.append_custom_entry(
                    APPROVAL_DECISION_CUSTOM_TYPE,
                    Some(decision_data(&decision)),
                )
            })
            .map_err(task_store_error)?;
            broker.resolve_local(&approval_id, ApprovalDecisionKind::Denied);
            self.core.emit(AgentSessionEvent::PermissionDecided {
                tool_name: view.record.tool.clone(),
                decision: ApprovalDecisionKind::Denied.as_str().to_string(),
                scope: None,
                reason: decision.reason,
                target: view.record.tool,
                approval_id: Some(approval_id),
            });
        }
        Ok(())
    }
}

fn check_generation(handle: &TaskHandle, target: TaskTarget) -> Result<TaskTarget, AgentToolError> {
    if handle
        .generation
        .is_some_and(|generation| generation != target.generation)
    {
        return Err(tool_error(
            "task_handle_stale_generation: generation does not match the current run",
        ));
    }
    Ok(target)
}

fn task_store_error(error: impl std::fmt::Display) -> AgentToolError {
    tool_error(format!("task_state_unavailable: {error}"))
}

fn task_control_outcome(
    handle: &TaskHandle,
    generation: u32,
    status: &str,
    terminal: Option<&str>,
) -> TaskOutcome {
    let mut details = serde_json::json!({
        "workId": handle.work_id,
        "runId": handle.run_id,
        "generation": generation,
        "status": status,
    });
    if let Some(terminal) = terminal {
        details["terminalStatus"] = serde_json::json!(terminal);
    }
    TaskOutcome {
        content: format!("task {} {status}", handle.run_id.0),
        details,
        is_error: false,
    }
}
