//! 把继续任务的工具请求送到会话续跑入口，沿用取消信号并将结果转换为工具响应。

use super::*;

impl AgentSession {
    pub(super) async fn continue_task(
        &self,
        events: &Arc<TaskEvents>,
        session_id: String,
        handle: &TaskHandle,
        target: TaskTarget,
        prompt: String,
        cancel: CancellationToken,
    ) -> Result<TaskOutcome, AgentToolError> {
        self.check_task_launch()?;
        if target.work.is_none() {
            return Err(tool_error("task_resume_requires_work_store"));
        }
        let continuation = cancel.child_token();
        // 恢复 future 内嵌 Work 生命周期的状态。会话线程桥上还有多层轮询和
        // 取消处理，将这段状态放在堆上，为同栈解码 Work 账本留出空间。
        let outcome = Box::pin(self.resume_work_for_run(
            handle.work_id,
            Some(&handle.run_id),
            prompt,
            Some(continuation.clone()),
            WorkOptions::default().with_event_sink(events.sink(session_id, continuation)),
        ))
        .await
        .map_err(|error| tool_error(format!("task_resume_rejected: {error}")))?;
        let details = serde_json::json!({
            "workId": outcome.request.work_id,
            "runId": outcome.request.run_id,
            "generation": target.generation.saturating_add(1),
            "attempt": target.generation.saturating_add(1),
            "status": outcome.result.terminal.status(),
            "terminal": outcome.result.terminal,
            "isolation": outcome.result.isolation,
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
}
