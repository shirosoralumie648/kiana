//! 旧版后台助手可能只有取消通知。仅用匹配的记录补齐工单，不能据此创建工单。

use std::collections::HashMap;

use tokio_util::sync::CancellationToken;

use crate::agent_session::{AgentSession, recovery_protocol::RecoveryError};
use crate::background::{BackgroundTaskStatus, BackgroundTaskTerminal};
use crate::subagent::work_store::WorkHeader;
use crate::subagent::{
    RunId, WorkId, WorkRecord, WorkRecovery, WorkResult, WorkTerminal, WorkUsage,
};

pub(super) type CancelledRuns = HashMap<(WorkId, RunId), BackgroundTaskTerminal>;

/// 任务表的工单编号由调用方提供，必须和工单账本里的反向关联同时成立。
pub(super) async fn collect(
    session: &AgentSession,
    parent: &str,
    headers: &[WorkHeader],
    cancel: &CancellationToken,
) -> Result<CancelledRuns, RecoveryError> {
    let mut cancelled = HashMap::new();
    let Some(manager) = session.background_task_manager() else {
        return Ok(cancelled);
    };
    let owners: HashMap<_, _> = headers
        .iter()
        .filter(|header| header.is_writable_by(parent))
        .map(|header| (header.work_id, header))
        .collect();
    let tasks = manager
        .list(parent)
        .await
        .map_err(|err| RecoveryError::Storage(err.to_string()))?;
    for task in tasks {
        if cancel.is_cancelled() {
            return Err(RecoveryError::Cancelled);
        }
        if !task.work_backed
            || task.task_id.trim().is_empty()
            || task.tool != "agent"
            || task.parent_session_id != parent
            || task.status != BackgroundTaskStatus::Cancelled
            || task.terminal_seq == 0
            || crate::background::record_is_live(&task)
        {
            continue;
        }
        let (Some(id), Some(run_id), Some(terminal)) = (task.work_id, task.run_id, task.terminal)
        else {
            continue;
        };
        if id <= 0 || run_id.trim().is_empty() || terminal.status != BackgroundTaskStatus::Cancelled
        {
            continue;
        }
        let matching = owners
            .get(&WorkId(id))
            .and_then(|header| header.runs.get(&run_id))
            .filter(|record| {
                record.parent_session_id == parent
                    && record.work_id.0 == id
                    && record.run_id.0 == run_id
                    && record.request.work_id == record.work_id
                    && record.request.run_id == record.run_id
                    && record.background_task_id.as_deref() == Some(task.task_id.as_str())
            });
        match matching {
            Some(record) if !record.is_terminal() => {
                cancelled.insert((record.work_id, record.run_id.clone()), terminal);
            }
            Some(_) => {}
            None => session.record_continuity_diagnostic(format!(
                "cancelled background task {} has no matching Work {} run {}; journal retained",
                task.task_id, id, run_id,
            )),
        }
    }
    Ok(cancelled)
}

/// 仅由启动恢复在排除活任务、受保护的运行和人工对账后调用。
pub(super) fn recovered_result(
    record: &WorkRecord,
    cancellations: &CancelledRuns,
    now: u64,
) -> Option<WorkResult> {
    let cancellation = cancellations.get(&(record.work_id, record.run_id.clone()));
    if cancellation.is_none()
        && record.request.recovery == WorkRecovery::Resume
        && record.request.resumable
        && record.session_file().is_some()
    {
        return None;
    }
    let mut result = WorkResult::interrupted(
        &record.request,
        "work interrupted: process lost",
        record.session_file().map(str::to_owned),
        record.created_at_ms,
        now,
    );
    if let Some(terminal) = cancellation {
        result.terminal = WorkTerminal::Cancelled {
            reason: terminal.reason.clone(),
        };
        result.finished_at_ms = terminal.finished_at_ms;
        result.usage = WorkUsage {
            input_tokens: terminal.usage.input_tokens,
            output_tokens: terminal.usage.output_tokens,
            total_tokens: terminal.usage.total_tokens,
            ..Default::default()
        };
    }
    Some(result)
}
