//! `wait` 工具：不轮询地等外部结果（超时、用户消息、后台任务变化或取消）。
//!
//! 等待期间不发模型请求。醒来只看状态，不按固定间隔反复查询。

use std::sync::{Arc, Weak};
use std::time::Duration;

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture, ToolExecutionMode,
};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::background::BackgroundTaskRecord;
use crate::background::model_tools::{
    output_result, owned_record, status_details, status_text, text_result, tool_error,
};
use crate::continuity::BackgroundReady;

use super::{Core, lock};

const NAME: &str = "wait";
const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_TIMEOUT_MS: u64 = 3_600_000;

fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "timeout_ms": {
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_TIMEOUT_MS,
                "default": DEFAULT_TIMEOUT_MS,
                "description": "Maximum time to wait in milliseconds (0..=3600000, default 60000). Timing out does not cancel anything."
            },
            "task_id": {
                "type": "string",
                "minLength": 1,
                "description": "Optional background task id. When given, wait until that task reaches a terminal state and return its status and output tail; without it, wait for any background task change or a user message."
            }
        }
    })
}

fn parse_timeout_ms(params: &Value) -> Result<u64, AgentToolError> {
    match params.get("timeout_ms") {
        None | Some(Value::Null) => Ok(DEFAULT_TIMEOUT_MS),
        Some(value) => value
            .as_u64()
            .filter(|timeout| *timeout <= MAX_TIMEOUT_MS)
            .ok_or_else(|| {
                tool_error(format!(
                    "wait timeout_ms must be an integer between 0 and {MAX_TIMEOUT_MS}"
                ))
            }),
    }
}

fn parse_task_id(params: &Value) -> Result<Option<String>, AgentToolError> {
    match params.get("task_id") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|task_id| !task_id.is_empty())
            .map(|task_id| Some(task_id.to_string()))
            .ok_or_else(|| tool_error("wait task_id must be a non-empty string")),
    }
}

fn elapsed_ms(start: tokio::time::Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

fn read_background_version(background: &Option<BackgroundReady>) -> Option<u64> {
    background
        .as_ref()
        .map(|(_, version, _)| version.load(std::sync::atomic::Ordering::SeqCst))
}

fn simple_result(reason: &str, elapsed: u64, text: impl Into<String>) -> AgentToolResult<Value> {
    text_result(
        text.into(),
        json!({"reason": reason, "elapsed_ms": elapsed}),
    )
}

fn task_details(record: &BackgroundTaskRecord, reason: &str, elapsed: u64) -> Value {
    let mut details = status_details(record, "wait");
    if let Some(object) = details.as_object_mut() {
        let terminal_reason = object.remove("reason").unwrap_or(Value::Null);
        object.insert("terminalReason".to_string(), terminal_reason);
        object.insert("reason".to_string(), Value::String(reason.to_string()));
        object.insert("elapsed_ms".to_string(), json!(elapsed));
    }
    details
}

fn task_result(
    record: &BackgroundTaskRecord,
    reason: &str,
    elapsed: u64,
    text: String,
) -> AgentToolResult<Value> {
    output_result(text, task_details(record, reason, elapsed), record)
}

fn timeout_result(
    record: Option<&BackgroundTaskRecord>,
    timeout_ms: u64,
    elapsed: u64,
) -> AgentToolResult<Value> {
    match record {
        Some(record) => {
            let text = format!(
                "{}\nTimed out after {timeout_ms} ms waiting for the task; it is still {}. \
                 The task keeps running.",
                status_text(record),
                record.status.as_str()
            );
            task_result(record, "timeout", elapsed, text)
        }
        None => simple_result(
            "timeout",
            elapsed,
            format!("Waited {timeout_ms} ms: no background task change and no user message."),
        ),
    }
}

fn background_changed_result(start: tokio::time::Instant) -> AgentToolResult<Value> {
    simple_result(
        "background_task",
        elapsed_ms(start),
        "A background task changed state. Use background_task to check its status or output.",
    )
}

async fn wait_for(
    core: &Arc<Core>,
    timeout_ms: u64,
    task_id: Option<String>,
    cancel: CancellationToken,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    let start = tokio::time::Instant::now();
    let deadline = start + Duration::from_millis(timeout_ms);
    let parent_session_id = core.session_id();
    let manager = core
        .continuity
        .as_ref()
        .and_then(|continuity| continuity.background_manager())
        .cloned();
    if let (Some(task_id), None) = (task_id.as_deref(), manager.as_ref()) {
        return Err(tool_error(format!("Background task not found: {task_id}")));
    }
    let background = core
        .continuity
        .as_ref()
        .and_then(|continuity| continuity.background_ready(&parent_session_id));
    // 等待开始前本会话已有待投递的后台通知：算一次已经发生的后台变化，立刻返回。
    if task_id.is_none()
        && background
            .as_ref()
            .is_some_and(|(_, _, pending)| *pending > 0)
    {
        return Ok(background_changed_result(start));
    }
    // 版本基线是进入等待时的值：只认等待期间新发生的变化。
    let mut seen_background_version = read_background_version(&background);

    loop {
        // 先登记唤醒，再查状态，避免在查完状态与等待之间漏掉一次通知。
        let state = core.pending_state();
        let steering_notified = state.steering.notified();
        tokio::pin!(steering_notified);
        steering_notified.as_mut().enable();
        let mut background_notified = background
            .as_ref()
            .map(|(ready, _, _)| Box::pin(ready.notified()));
        if let Some(notified) = background_notified.as_mut() {
            notified.as_mut().enable();
        }
        let background_version = read_background_version(&background);
        let background_changed = background_version != seen_background_version;
        seen_background_version = background_version;

        let record = match (task_id.as_deref(), manager.as_ref()) {
            (Some(task_id), Some(manager)) => {
                let record = owned_record(manager, &parent_session_id, task_id).await?;
                if record.is_terminal() {
                    let text = format!(
                        "{}\nThe task reached a terminal state.",
                        status_text(&record)
                    );
                    return Ok(task_result(
                        &record,
                        "background_task",
                        elapsed_ms(start),
                        text,
                    ));
                }
                Some(record)
            }
            _ => None,
        };
        if core.agent.has_queued_messages() {
            return Ok(simple_result(
                "user_message",
                elapsed_ms(start),
                "A user message arrived while waiting. Read the user's message and continue.",
            ));
        }
        if cancel.is_cancelled() {
            return Ok(simple_result(
                "cancelled",
                elapsed_ms(start),
                "Wait was cancelled.",
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(timeout_result(
                record.as_ref(),
                timeout_ms,
                elapsed_ms(start),
            ));
        }

        let mut background_woke = background_changed && task_id.is_none();
        if !background_woke {
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    return Ok(simple_result("cancelled", elapsed_ms(start), "Wait was cancelled."));
                }
                () = steering_notified => {}
                () = async {
                    match background_notified.as_mut() {
                        Some(notified) => notified.as_mut().await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    // Notify 可能留下旧 permit（notify_one）造成伪唤醒：醒来重读版本，确认真的变了。
                    let version = read_background_version(&background);
                    if version != seen_background_version {
                        seen_background_version = version;
                        background_woke = true;
                    }
                }
                () = tokio::time::sleep_until(deadline) => {}
            }
        }
        if background_woke && task_id.is_none() {
            return Ok(background_changed_result(start));
        }
    }
}

struct WaitExecute {
    core: Weak<Core>,
}

impl ToolDefinitionExecute for WaitExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let timeout_ms = parse_timeout_ms(&params)?;
            let task_id = parse_task_id(&params)?;
            let core = self
                .core
                .upgrade()
                .ok_or_else(|| tool_error("the session is not running; cannot wait"))?;
            let cancel = signal.cloned().unwrap_or_default();
            wait_for(&core, timeout_ms, task_id, cancel).await
        })
    }
}

impl Core {
    pub(super) fn wait_tool_definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.to_string(),
            label: NAME.to_string(),
            description: "Wait for an external result without polling: returns when timeout_ms \
                expires, the user sends a message, a background task changes state, or the call \
                is cancelled. With task_id, waits for that background task to reach a terminal \
                state and returns its status and output tail. Use this instead of repeatedly \
                checking status. Timing out does not cancel the task."
                .to_string(),
            parameters: parameters(),
            prompt_snippet: None,
            prompt_guidelines: None,
            constrained_sampling: None,
            #[cfg(feature = "tui")]
            render_shell: None,
            prepare_arguments: None,
            output_schema: None,
            exposure: None,
            namespace: None,
            reaches_tools: None,
            annotations: None,
            default_active: Some(true),
            prepare_loadout: None,
            execution_mode: Some(ToolExecutionMode::Sequential),
            execute: Arc::new(WaitExecute {
                core: lock(&self.self_ref).clone(),
            }),
            #[cfg(feature = "tui")]
            render_call: None,
            #[cfg(feature = "tui")]
            render_result: None,
        }
    }
}
