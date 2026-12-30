//! Deliver background events only to their owning conversation. Home and
//! Agent each have their own scope even when no Work is selected.

use super::*;
use kiana_agent_core::types::{PrepareRequestContext, PrepareRequestFn};

fn append_background_output_tail(content: &mut String, output_path: &str) -> Option<String> {
    let output_tail = crate::background::read_output_tail(output_path, 2048);
    if let Some(tail) = output_tail.as_deref().filter(|tail| !tail.is_empty()) {
        content.push_str("\nOutput tail:\n");
        content.push_str(tail);
    }
    output_tail
}

impl Core {
    pub(super) fn active_notification_scope(&self) -> (Option<i64>, Option<String>) {
        let (work_id, uid, legacy) = self.with_session(|manager| {
            let (work_id, uid, legacy) =
                crate::work_context::scope_focus(crate::work_context::work_branch_rev(manager));
            (work_id, uid.map(str::to_owned), legacy)
        });
        if legacy {
            return (None, None);
        }
        // Home and a direct Agent conversation both lack a selected Work.
        // Use the same reserved namespace as the Home checkpoint. A real
        // task still carries its actual work_id and run_id separately.
        if work_id.is_none() && uid.is_none() && self.on_pm_home() {
            return (
                None,
                Some(crate::work_context::home_checkpoint_uid(&self.session_id())),
            );
        }
        let uid = uid.or_else(|| work_id.and_then(|id| self.known_work_uid(id)));
        (work_id.map(|id| id.0), uid)
    }

    pub(super) fn bind_async_hook_dispatch(&self) {
        self.bind_lifetime(&self.config_watch_cancel);
        if self.config_watch_cancel.is_cancelled() || self.rewake_bound.get().is_some() {
            return;
        }
        let Some(local) = session_local_set() else {
            return;
        };
        if self.rewake_bound.set(()).is_err() {
            return;
        }

        let previous = self.agent.prepare_request();
        let runtime = Arc::downgrade(&self.hook_runtime);
        let prepare: PrepareRequestFn = Arc::new(move |request: PrepareRequestContext, signal| {
            let previous = previous.clone();
            let runtime = runtime.clone();
            Box::pin(async move {
                let mut update = previous?(request, signal.clone()).await?;
                if let Some(context) = &mut update.context
                    && !signal.as_ref().is_some_and(CancellationToken::is_cancelled)
                    && let Some(runtime) = runtime.upgrade()
                {
                    context.messages.extend(
                        runtime
                            .take_rewakes(usize::MAX)
                            .into_iter()
                            .map(|(_, message)| message.to_agent_message()),
                    );
                }
                Some(update)
            })
        });
        self.agent.set_prepare_request(Some(prepare));

        let runtime = Arc::clone(&self.hook_runtime);
        let weak = lock(&self.self_ref).clone();
        let closed = self.config_watch_cancel.clone();
        let background = self
            .continuity
            .as_ref()
            .and_then(|state| state.background_ready(&self.session_id()));
        local.spawn_local(async move {
            loop {
                tokio::select! {
                    biased;
                    () = closed.cancelled() => {
                        runtime.cancel_async_hooks();
                        break;
                    }
                    () = runtime.rewake_ready.notified() => {}
                    () = async {
                        match &background {
                            Some((ready, _, _)) => ready.notified().await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {}
                }
                let Some(core) = weak.upgrade() else { break };
                if core.is_streaming_active()
                    || core.is_emitting_agent_settled.load(Ordering::SeqCst)
                    || core.rewake_pauses.load(Ordering::SeqCst) != 0
                    || lock(&core.compaction_abort).is_some()
                {
                    continue;
                }
                // The journal owns the result. Posting it cannot authorize a
                // second invocation, change focus, or start a paid model call.
                core.deliver_idle_pm_notifications();
                let Some((event, message)) = runtime.take_rewakes(1).pop() else {
                    continue;
                };
                if let Err(error) = core
                    .start_run(BeforeAgentStartTrigger::Custom { message }, None)
                    .await
                    && !closed.is_cancelled()
                {
                    core.emit(AgentSessionEvent::HookNotification {
                        message: format!("Async hook could not start a model request: {error}"),
                        level: "warning".to_owned(),
                        hook_event: event.as_str().to_owned(),
                    });
                }
            }
        });
        self.rewake_ready.notify_one();
    }

    /// Post only to the currently selected PM conversation. A switch back to
    /// that conversation or settling the current turn wakes the drain again.
    pub(super) fn deliver_idle_pm_notifications(&self) {
        if self.prompt_mode() != kiana_resources::system_prompt::PromptMode::WorkMasterPm
            || self.is_agent_run_active.load(Ordering::SeqCst)
            || self.side_active()
            || self
                .continuity
                .as_ref()
                .is_none_or(|state| state.pending_background_notifications() == 0)
        {
            return;
        }
        for message in self.scoped_background_messages(true) {
            match self.append_custom_message(&message) {
                Ok(()) => self.ack_background_notification_message(&message),
                Err(error) => {
                    // Leave the durable delivery unacknowledged for recovery.
                    self.emit(AgentSessionEvent::HookNotification {
                        message: format!("Unable to save a PM task notification: {error}"),
                        level: "warning".into(),
                        hook_event: "background_task_completed".into(),
                    });
                }
            }
        }
    }

    /// 把待投递的后台任务终态转成 PM 空闲时或下一轮请求中的自定义消息。
    ///
    /// 通知来自 durable journal 的进程内投递队列（见 `background::durable`）；这里取走
    /// 后由 agent 的 MessageEnd 持久化为 `kiana.background-task` 自定义条目，因此父会话
    /// 之后的轮次仍能在 canonical 里看到它。
    pub(super) fn take_background_notification_messages(&self) -> Vec<CustomMessage> {
        self.scoped_background_messages(false)
    }

    fn scoped_background_messages(&self, work_runs_only: bool) -> Vec<CustomMessage> {
        if self.side_active() {
            return Vec::new();
        }
        let Some(continuity) = &self.continuity else {
            return Vec::new();
        };
        let (active_work_id, active_work_uid) = self.active_notification_scope();
        let notifications = continuity.take_scoped_background(
            &self.session_id(),
            active_work_id,
            active_work_uid.as_deref(),
            work_runs_only,
        );
        if notifications.is_empty() {
            return Vec::new();
        }
        self.record_project_pm_background_results(&notifications);
        // A crash may follow the transcript write but precede the journal
        // acknowledgement. Acknowledge that exact delivery without replaying
        // its notification, notification hook or tool invocation.
        let recorded = self.recorded_background_notifications();
        let mut hook_inputs = Vec::with_capacity(notifications.len());
        let messages = notifications
            .into_iter()
            .filter(|notification| {
                if recorded.contains(&(notification.task_id.clone(), notification.terminal_seq)) {
                    continuity.ack_background_notification(&notification.task_id, notification.terminal_seq);
                    false
                } else { true }
            })
            .map(|notification| {
                let summary = match (&notification.reason, notification.exit_code) {
                    (Some(reason), _) => reason.clone(),
                    (None, Some(code)) => format!("exit code {code}"),
                    (None, None) => "no reason recorded".to_string(),
                };
                // `content` 必须是字符串：custom-role 投影把非 string/array 内容
                // 转成空 user turn，模型只看到一条空消息。结构化字段放进 details，
                // ack 也从 details 读取。
                let status = notification.status.as_str();
                let truncated = if notification.output_truncated {
                    ", truncated"
                } else {
                    ""
                };
                let pm_report = self.prompt_mode() == kiana_resources::system_prompt::PromptMode::WorkMasterPm
                    && notification.work_id.is_some() && notification.run_id.is_some();
                let charge_source = continuity
                    .background_manager()
                    .and_then(|manager| manager.charge_source_for_task(&notification.task_id));
                let completion_notice = charge_source
                    .and_then(|source| source.completion_notice(notification.status));
                let mut content = if let (Some(work), Some(run)) =
                    (notification.work_id, &notification.run_id)
                    && pm_report
                {
                    // Never promote free-form error output into an instruction
                    // for the PM. The evidence panel carries the full receipt.
                    let verification = notification.verification
                        .map(|v| format!("Host verification: {}", v.as_str()))
                        .unwrap_or_else(|| "Inspect the Work for verification and evidence.".to_owned());
                    format!("Work #{work} · {status} · {verification}\nRun {run} · {}", notification.task_id)
                } else { format!(
                    "Background task {} finished: status={status}, summary={summary}, output={} ({} bytes{truncated}).",
                    notification.task_id, notification.output_path, notification.output_bytes,
                ) };
                if let Some(notice) = completion_notice.as_deref() {
                    content.push('\n');
                    content.push_str(notice);
                }
                let output_tail =
                    append_background_output_tail(&mut content, &notification.output_path);
                hook_inputs.push(self.hook_input(HookEvent::Notification).with_notification(
                    "background_task_completed",
                    content.clone(),
                    "Background task finished",
                ));
                CustomMessage {
                    role: kiana_session_core::messages::CustomRole::Custom,
                    custom_type: "kiana.background-task".to_string(),
                    content: serde_json::Value::String(content),
                    display: true,
                    details: Some(serde_json::json!({
                        "taskId": notification.task_id,
                        "deliveredAt": now_ms(),
                        "pmReport": pm_report,
                        "terminalSeq": notification.terminal_seq,
                        "status": status,
                        "reason": notification.reason,
                        "exitCode": notification.exit_code,
                        "outputPath": notification.output_path,
                        "outputBytes": notification.output_bytes,
                        "outputTruncated": notification.output_truncated,
                        "summary": summary,
                        "parentSessionId": notification.parent_session_id,
                        "parentTurnId": notification.parent_turn_id,
                        "tool": notification.tool,
                        "workId": notification.work_id,
                        "runId": notification.run_id,
                        "verification": notification.verification,
                        "acceptanceStatus": notification.acceptance.as_ref().map(|a| a.status.as_str()),
                        "scopeWorkId": notification.scope_work_id,
                        "scopeWorkUid": notification.scope_work_uid,
                        "chargeSource": charge_source.map(|source| source.as_str()),
                        "completionNotice": completion_notice,
                        "outputTail": output_tail,
                    })),
                    timestamp: now_ms() as f64,
                }
            })
            .collect();
        if !hook_inputs.is_empty() {
            // 只为本次取走的通知派发 hook，模型消息的投递与确认照常进行。
            self.spawn_notification_hooks(hook_inputs);
        }
        messages
    }

    fn record_project_pm_background_results(
        &self,
        notifications: &[crate::background::BackgroundTaskNotification],
    ) {
        for notification in notifications {
            self.record_project_pm_background_result(notification);
        }
    }

    fn recorded_background_notifications(&self) -> std::collections::HashSet<(String, u64)> {
        self.with_session(|manager| {
            crate::work_context::work_branch_rev(manager)
                .filter_map(|entry| {
                    let SessionEntry::CustomMessage(entry) = entry else {
                        return None;
                    };
                    if entry.custom_type != "kiana.background-task" {
                        return None;
                    }
                    let details = entry.details.as_ref()?;
                    Some((
                        details["taskId"].as_str()?.to_owned(),
                        details["terminalSeq"].as_u64()?,
                    ))
                })
                .collect()
        })
    }

    /// A replay may arrive after another phase has started. Match its original
    /// assignment, never the currently focused Work or the latest project run.
    fn record_project_pm_background_result(
        &self,
        notification: &crate::background::BackgroundTaskNotification,
    ) {
        use crate::subagent::task_tool::PROJECT_ENTRY;
        let owner = &notification.parent_session_id;
        if self.prompt_mode() != kiana_resources::system_prompt::PromptMode::WorkMasterPm
            || owner != &self.session_id()
        {
            return;
        }
        let (Some(work_id), Some(run_id)) = (notification.work_id, notification.run_id.as_deref())
        else {
            return;
        };
        let home = format!("pm-home:{owner}");
        let candidate = self.with_session(|manager| {
            crate::work_context::work_branch_rev(manager)
                .filter_map(|entry| {
                    let SessionEntry::Custom(custom) = entry else {
                        return None;
                    };
                    let data = custom.data.as_ref()?;
                    let uid = data["workUid"].as_str()?;
                    let scope_matches = match notification.scope_work_uid.as_deref() {
                        Some(scope) if scope == home => notification.scope_work_id.is_none(),
                        Some(scope) => scope == uid && notification.scope_work_id == Some(work_id),
                        None => notification.scope_work_id == Some(work_id),
                    };
                    (custom.custom_type == PROJECT_ENTRY
                        && scope_matches
                        && data["owner"] == *owner
                        && data["role"] == "project_pm"
                        && data["workId"] == work_id
                        && data["runId"] == run_id
                        && data["taskId"] == notification.task_id
                        && data["projectPmId"] == format!("project-pm:{uid}")
                        && matches!(
                            data["action"].as_str(),
                            Some("worker_started" | "worker_result")
                        ))
                    .then_some(data)
                })
                .next()
                .filter(|data| data["action"] == "worker_started")
                .cloned()
        });
        let Some(mut result) = candidate else { return };
        let completed = notification.status == crate::background::BackgroundTaskStatus::Completed;
        let requested = result["verificationRequested"].as_bool().unwrap_or(false);
        let checks = notification.acceptance.as_ref();
        let verdict = notification.verification;
        result["action"] = serde_json::json!("worker_result");
        result["workerStatus"] = serde_json::json!(if completed {
            "success"
        } else {
            notification.status.as_str()
        });
        result["workerSucceeded"] = serde_json::json!(
            completed
                && checks.is_some_and(crate::acceptance::AcceptanceReport::all_hold)
                && (!requested || verdict == Some(crate::subagent::WorkVerdict::Accepted))
        );
        result["terminalSeq"] = serde_json::json!(notification.terminal_seq);
        result["acceptanceStatus"] =
            serde_json::json!(checks.map(|a| a.status.as_str()).unwrap_or("missing"));
        result["verificationStatus"] =
            serde_json::json!(verdict.map(|v| v.as_str()).unwrap_or(if requested {
                "unverified"
            } else {
                "not_requested"
            }));
        if let Err(error) = self.append_work_control(owner, PROJECT_ENTRY, result)
            && let Some(continuity) = &self.continuity
        {
            continuity.push_diagnostic(format!(
                "cannot record background Project PM result for {}: {error}",
                notification.task_id
            ));
        }
    }

    /// `kiana.background-task` 自定义消息落盘后确认对应的 durable 投递。
    pub(super) fn ack_background_notification_message(&self, custom: &CustomMessage) {
        if custom.custom_type != "kiana.background-task" {
            return;
        }
        let details = custom.details.as_ref();
        let task_id = details
            .and_then(|details| details.get("taskId"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                custom
                    .content
                    .get("taskId")
                    .and_then(serde_json::Value::as_str)
            });
        let Some(task_id) = task_id else {
            return;
        };
        let terminal_seq = details
            .and_then(|details| details.get("terminalSeq"))
            .and_then(serde_json::Value::as_u64)
            .or_else(|| {
                custom
                    .content
                    .get("terminalSeq")
                    .and_then(serde_json::Value::as_u64)
            });
        let Some(terminal_seq) = terminal_seq else {
            return;
        };
        // take 已按父会话过滤；这里再防御一次，避免持久化旧格式消息时误 ack 兄弟会话。
        if details
            .and_then(|details| details.get("parentSessionId"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|parent| parent != self.session_id())
        {
            return;
        }
        if let Some(continuity) = self.continuity.as_ref() {
            continuity.ack_background_notification(task_id, terminal_seq);
        }
    }
}

impl AgentSession {
    /// Ends when the session closes.
    pub(crate) fn lifetime(&self) -> CancellationToken {
        self.core.config_watch_cancel.child_token()
    }

    /// Run something the user started without holding the conversation, and
    /// say how it ended once it is done. `task` returns the text and level.
    pub(crate) fn run_beside_conversation<F>(&self, event: &'static str, task: F)
    where
        F: Future<Output = (String, &'static str)> + 'static,
    {
        let core = lock(&self.core.self_ref).clone();
        spawn_on_session_thread(async move {
            let (message, level) = task.await;
            if let Some(core) = core.upgrade() {
                core.emit(AgentSessionEvent::HookNotification {
                    message,
                    level: level.to_owned(),
                    hook_event: event.to_owned(),
                });
            }
        });
    }
}
