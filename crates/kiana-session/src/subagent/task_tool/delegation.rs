use super::*;

/// 在会话线程上执行一次真实委派（由 `TaskDelegator` 的会话实现调用）。
pub async fn run_delegation(
    session: &AgentSession,
    request: TaskRequest,
    cancel: Option<CancellationToken>,
) -> Result<TaskOutcome, AgentToolError> {
    run_delegation_with_options(session, request, cancel, WorkOptions::default()).await
}

pub(crate) async fn run_delegation_with_options(
    session: &AgentSession,
    request: TaskRequest,
    cancel: Option<CancellationToken>,
    mut work_options: WorkOptions,
) -> Result<TaskOutcome, AgentToolError> {
    let degradation_reason =
        crate::work_d0::routing_types::DegradationReason::DefaultSerial.as_str();
    let agent = request
        .subagent_type
        .clone()
        .unwrap_or_else(|| "general-purpose".to_string());
    let store = session.durable_work_store();
    let session_dir = if request.resumable {
        let store = store.as_ref().ok_or_else(|| {
            tool_error("work_store_unavailable: resumable work requires a durable work store")
        })?;
        work_options.recovery = crate::subagent::WorkRecovery::Resume;
        Some(
            store
                .offline_session_path(&session.session_id())
                .join("worker-transcripts"),
        )
    } else {
        None
    };
    let runtime_options = crate::subagent::SubagentRuntimeOptions {
        session_dir,
        acceptance_criteria: request.acceptance_criteria.clone(),
        ..Default::default()
    };
    // P3：默认委派保持 Headless（Ask→Deny）；宿主需要审批时通过 WorkOptions
    // 显式选择 `WorkApproval::Interactive`，Broker 才有权挂起并等待决定。
    // 在 RPC/TUI 的审批传输接线前，不把“无路可批”的阻塞变成默认行为。
    work_options.approval = crate::subagent::WorkApproval::Headless;
    // P1：有显式 active Work 时，委派追加为该 Work 的 Run（WorkId 稳定）；
    // 没有焦点时保持旧行为（每次委派创建新 Work）。
    work_options.work_id = session.active_work();
    // 产品委派默认严格：Worker 成功只是提交，Unverified/Failed 都拒绝。
    work_options.acceptance_policy = crate::subagent::WorkAcceptancePolicy::RequirePassed;
    let persisted = store.is_some();
    work_options.store = store.map(|store| store as Arc<dyn crate::subagent::WorkStore>);

    let parent_turn_id = session.current_turn_id();
    if request.run_in_background {
        if session.background_task_manager().is_none() {
            return Err(tool_error(
                "background_continuity_unavailable: background work requires continuity.background",
            ));
        }
        if !persisted {
            return Err(tool_error(
                "work_store_unavailable: background work requires a durable work store",
            ));
        }
        let handle = session
            .spawn_named_subagent_with_work_in_background(
                &agent,
                runtime_options,
                request.prompt.clone(),
                cancel,
                work_options,
            )
            .await
            .map_err(|error| tool_error(format!("task_launch_rejected: {error}")))?;
        return Ok(TaskOutcome {
            content: format!(
                "task {} queued in the background (agent `{agent}`, work {}, run {})",
                handle.task_id, handle.work_id.0, handle.run_id.0
            ),
            details: json!({
                "background": true,
                "taskId": handle.task_id,
                "workId": handle.work_id.0,
                "runId": handle.run_id.0,
                "generation": 1,
                "degradationReason": degradation_reason,
                "outputPath": handle.output_path.to_string_lossy(),
                "isolation": null,
                "agent": agent,
                "description": request.description,
                "parentTurnId": parent_turn_id,
                "status": "background",
                "acceptanceCriteria": request.acceptance_criteria,
                "persisted": true,
            }),
            is_error: false,
        });
    }
    let outcome = session
        .spawn_named_subagent_with_work(
            &agent,
            runtime_options,
            request.prompt.clone(),
            cancel,
            work_options,
        )
        .await
        .map_err(|error| tool_error(format!("task_launch_rejected: {error}")))?;

    Ok(foreground_task_outcome(
        session,
        request,
        agent,
        parent_turn_id,
        persisted,
        outcome,
    ))
}

fn foreground_task_outcome(
    session: &AgentSession,
    request: TaskRequest,
    agent: String,
    parent_turn_id: String,
    persisted: bool,
    outcome: crate::subagent::WorkRunOutcome,
) -> TaskOutcome {
    let degradation_reason =
        crate::work_d0::routing_types::DegradationReason::DefaultSerial.as_str();
    let spawn_entry = session.with_session_manager_mut(|manager| {
        crate::subagent::record_spawn_in_parent(manager, &outcome.outcome.link)
            .map_err(|error| error.to_string())
    });

    let final_text = outcome
        .outcome
        .messages
        .iter()
        .rev()
        .find_map(|message| message.as_assistant())
        .and_then(|message| crate::subagent::runner::assistant_text(Some(message)))
        .unwrap_or_default();
    let (is_error, terminal_text) = describe_terminal(&outcome.result.terminal);
    let mut content = if final_text.trim().is_empty() {
        format!(
            "task {} {} (agent `{agent}`, work {})",
            outcome.result.work_id.0,
            outcome.result.terminal.status(),
            outcome.result.work_id.0
        )
    } else if terminal_text.is_empty() {
        final_text
    } else {
        format!("{terminal_text}\n\n{final_text}")
    };

    if let Some(isolation) = &outcome.result.isolation {
        content.push_str(&format!(
            "\n\nIsolation: {} (retained: {})",
            isolation.path, isolation.retained
        ));
    }
    let details = json!({
        "workId": outcome.result.work_id.0,
        "runId": outcome.result.run_id.as_ref().map(|run| run.0.clone()),
        "generation": 1,
        "degradationReason": degradation_reason,
        "status": outcome.result.terminal.status(),
        "terminal": outcome.result.terminal,
        "agent": agent,
        "description": request.description,
        "parentTurnId": parent_turn_id,
        "sessionFile": outcome.result.session_file,
        "acceptance": outcome.result.acceptance,
        "isolation": outcome.result.isolation,
        "acceptanceCriteria": request.acceptance_criteria,
        "persisted": persisted && outcome.store_error.is_none(),
        "storeError": outcome.store_error,
        "spawnEntry": match &spawn_entry {
            Ok(_) => Value::Bool(true),
            Err(error) => Value::String(error.clone()),
        },
    });
    TaskOutcome {
        content,
        details,
        is_error,
    }
}

/// 终态 → (是否失败, 前缀文本)。成功终态的前缀为空，由最终助手文本承担内容。
fn describe_terminal(terminal: &WorkTerminal) -> (bool, String) {
    match terminal {
        WorkTerminal::Success { .. } => (false, String::new()),
        WorkTerminal::Failed { error, stop_reason } => {
            let stop = stop_reason
                .as_deref()
                .map(|reason| format!(" (stop reason: {reason})"))
                .unwrap_or_default();
            (true, format!("task failed: {error}{stop}"))
        }
        WorkTerminal::Cancelled { reason } => (
            true,
            format!(
                "task cancelled{}",
                reason
                    .as_deref()
                    .map(|reason| format!(": {reason}"))
                    .unwrap_or_default()
            ),
        ),
        WorkTerminal::TimedOut { reason } => (
            true,
            format!(
                "task timed out{}",
                reason
                    .as_deref()
                    .map(|reason| format!(": {reason}"))
                    .unwrap_or_default()
            ),
        ),
        WorkTerminal::Suspended { reason } => (true, format!("task suspended: {reason}")),
        WorkTerminal::Skipped { reason } => (true, format!("task skipped: {reason}")),
    }
}
