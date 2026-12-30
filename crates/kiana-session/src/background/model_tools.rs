//! 模型可见的后台任务工具：`background_task` 与 `cancel_background_task`。
//!
//! 这两个工具绑定到创建它们的父会话 id，只能查看/停止同一会话的任务；其他会话的
//! task id 与不存在的 task id 一律返回 `Background task not found`，不泄露存在性。
//! `wait` 超时只返回当前状态，不会取消任务。

use std::sync::Arc;
use std::time::Duration;

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture, ToolExecutionMode,
};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::closeout::STOP_ENTRY_TOOL;
use super::{BackgroundTaskManager, BackgroundTaskRecord, read_output_tail};

/// 模型查看后台任务状态的工具名。
pub(crate) const BACKGROUND_TASK_TOOL_NAME: &str = "background_task";
/// 模型停止后台任务的工具名（与收尾入口常量保持一致）。
pub(crate) const CANCEL_BACKGROUND_TASK_TOOL_NAME: &str = STOP_ENTRY_TOOL;

const DEFAULT_WAIT_TIMEOUT_MS: u64 = 30_000;
const MAX_WAIT_TIMEOUT_MS: u64 = 300_000;
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(50);
const OUTPUT_TAIL_BYTES: usize = 16 * 1024;

/// 构造 `background_task` 工具定义，绑定到 `parent_session_id`。
pub(crate) fn background_task_definition(
    manager: Arc<BackgroundTaskManager>,
    parent_session_id: String,
) -> ToolDefinition {
    ToolDefinition {
        name: BACKGROUND_TASK_TOOL_NAME.to_string(),
        label: BACKGROUND_TASK_TOOL_NAME.to_string(),
        description: "Inspect, read output from, or wait for a background bash task started in \
            this session (either with background=true or moved to the background after a \
            foreground timeout). Only tasks belonging to the current session are visible. \
            Waiting does not cancel the task when timeout_ms expires."
            .to_string(),
        prompt_snippet: None,
        prompt_guidelines: None,
        parameters: json!({
            "type": "object",
            "required": ["task_id"],
            "properties": {
                "task_id": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Task id returned when the background command started (for example the id after \"Background task started:\")."
                },
                "action": {
                    "type": "string",
                    "enum": ["status", "output", "wait"],
                    "description": "What to do: \"status\" reports the current state, \"output\" returns the tail of the output file, and \"wait\" polls until the task reaches a terminal state or timeout_ms expires. Defaults to \"status\"."
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_WAIT_TIMEOUT_MS,
                    "description": "For action \"wait\" only: maximum time to wait in milliseconds (0..=300000, default 30000). Expiring does not cancel the task."
                }
            }
        }),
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
        execute: Arc::new(BackgroundTaskExecute {
            manager,
            parent_session_id,
        }),
        #[cfg(feature = "tui")]
        render_call: None,
        #[cfg(feature = "tui")]
        render_result: None,
    }
}

/// 构造 `cancel_background_task` 工具定义，绑定到 `parent_session_id`。
pub(crate) fn cancel_background_task_definition(
    manager: Arc<BackgroundTaskManager>,
    parent_session_id: String,
) -> ToolDefinition {
    ToolDefinition {
        name: CANCEL_BACKGROUND_TASK_TOOL_NAME.to_string(),
        label: CANCEL_BACKGROUND_TASK_TOOL_NAME.to_string(),
        description: "Request cancellation of a running background task that belongs to this \
            session and report its final status. Tasks from other sessions are not visible."
            .to_string(),
        prompt_snippet: None,
        prompt_guidelines: None,
        parameters: json!({
            "type": "object",
            "required": ["task_id"],
            "properties": {
                "task_id": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Task id of the background task to stop."
                }
            }
        }),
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
        execute: Arc::new(CancelBackgroundTaskExecute {
            manager,
            parent_session_id,
        }),
        #[cfg(feature = "tui")]
        render_call: None,
        #[cfg(feature = "tui")]
        render_result: None,
    }
}

struct BackgroundTaskExecute {
    manager: Arc<BackgroundTaskManager>,
    parent_session_id: String,
}

impl ToolDefinitionExecute for BackgroundTaskExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let task_id = parse_task_id(BACKGROUND_TASK_TOOL_NAME, &params)?;
            let action = parse_action(&params)?;
            match action {
                "status" => {
                    let record =
                        owned_record(&self.manager, &self.parent_session_id, &task_id).await?;
                    Ok(text_result(
                        status_text(&record),
                        status_details(&record, "status"),
                    ))
                }
                "output" => {
                    let record =
                        owned_record(&self.manager, &self.parent_session_id, &task_id).await?;
                    let details = status_details(&record, "output");
                    Ok(output_result(status_text(&record), details, &record))
                }
                "wait" => {
                    let timeout_ms = parse_timeout_ms(&params)?;
                    wait_for_task(
                        &self.manager,
                        &self.parent_session_id,
                        &task_id,
                        timeout_ms,
                        signal,
                    )
                    .await
                }
                _ => unreachable!("parse_action only returns known actions"),
            }
        })
    }
}

struct CancelBackgroundTaskExecute {
    manager: Arc<BackgroundTaskManager>,
    parent_session_id: String,
}

impl ToolDefinitionExecute for CancelBackgroundTaskExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let task_id = parse_task_id(CANCEL_BACKGROUND_TASK_TOOL_NAME, &params)?;
            let before = owned_record(&self.manager, &self.parent_session_id, &task_id).await?;
            if before.is_terminal() {
                let mut details = status_details(&before, "cancel");
                details["cancelRequested"] = Value::Bool(false);
                let text = format!(
                    "Background task {task_id} already finished with status {}.",
                    before.status.as_str()
                );
                return Ok(text_result(text, details));
            }

            let requested = self.manager.cancel(&task_id).await.map_err(|error| {
                tool_error(format!(
                    "Failed to cancel background task {task_id}: {error}"
                ))
            })?;
            let after = owned_record(&self.manager, &self.parent_session_id, &task_id).await?;
            let text = if requested {
                if after.is_terminal() {
                    format!(
                        "Background task {task_id} stopped: status={}.",
                        after.status.as_str()
                    )
                } else {
                    format!(
                        "Cancel requested for background task {task_id}; current status: {}.",
                        after.status.as_str()
                    )
                }
            } else if after.is_terminal() {
                format!(
                    "Background task {task_id} already finished with status {}.",
                    after.status.as_str()
                )
            } else {
                format!(
                    "Background task {task_id} has no live task to cancel in this process; current status: {}.",
                    after.status.as_str()
                )
            };
            let mut details = status_details(&after, "cancel");
            details["cancelRequested"] = Value::Bool(requested);
            Ok(text_result(text, details))
        })
    }
}

fn parse_task_id(tool_name: &str, params: &Value) -> Result<String, AgentToolError> {
    params
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|task_id| !task_id.is_empty())
        .map(str::to_string)
        .ok_or_else(|| tool_error(format!("{tool_name} requires a non-empty task_id")))
}

fn parse_action(params: &Value) -> Result<&str, AgentToolError> {
    match params.get("action") {
        None | Some(Value::Null) => Ok("status"),
        Some(Value::String(action)) => match action.as_str() {
            "status" | "output" | "wait" => Ok(action.as_str()),
            other => Err(tool_error(format!(
                "Invalid background_task action: {other} (expected status, output, or wait)"
            ))),
        },
        Some(_) => Err(tool_error(
            "background_task action must be status, output, or wait",
        )),
    }
}

fn parse_timeout_ms(params: &Value) -> Result<u64, AgentToolError> {
    match params.get("timeout_ms") {
        None | Some(Value::Null) => Ok(DEFAULT_WAIT_TIMEOUT_MS),
        Some(value) => value
            .as_u64()
            .filter(|timeout| *timeout <= MAX_WAIT_TIMEOUT_MS)
            .ok_or_else(|| {
                tool_error(format!(
                    "background_task timeout_ms must be an integer between 0 and {MAX_WAIT_TIMEOUT_MS}"
                ))
            }),
    }
}

pub(crate) async fn owned_record(
    manager: &Arc<BackgroundTaskManager>,
    parent_session_id: &str,
    task_id: &str,
) -> Result<BackgroundTaskRecord, AgentToolError> {
    match manager.task(task_id).await {
        Ok(Some(record)) if record.parent_session_id == parent_session_id => Ok(record),
        Ok(_) => Err(tool_error(format!("Background task not found: {task_id}"))),
        Err(error) => Err(tool_error(format!(
            "Failed to read background task {task_id}: {error}"
        ))),
    }
}

async fn wait_for_task(
    manager: &Arc<BackgroundTaskManager>,
    parent_session_id: &str,
    task_id: &str,
    timeout_ms: u64,
    signal: Option<&CancellationToken>,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    let cancel = signal.cloned().unwrap_or_default();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if cancel.is_cancelled() {
            return Err(tool_error("background_task wait was cancelled"));
        }
        let record = owned_record(manager, parent_session_id, task_id).await?;
        if record.is_terminal() {
            let details = status_details(&record, "wait");
            return Ok(output_result(status_text(&record), details, &record));
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            let mut details = status_details(&record, "wait");
            details["terminal"] = Value::Bool(false);
            let text = format!(
                "{}\nTimed out after {timeout_ms} ms waiting for the task; it is still {}. \
                 The task keeps running.",
                status_text(&record),
                record.status.as_str()
            );
            return Ok(output_result(text, details, &record));
        }
        let step = (deadline - now).min(WAIT_POLL_INTERVAL);
        tokio::select! {
            () = cancel.cancelled() => {
                return Err(tool_error("background_task wait was cancelled"));
            }
            () = tokio::time::sleep(step) => {}
        }
    }
}

pub(crate) fn status_text(record: &BackgroundTaskRecord) -> String {
    let mut text = format!(
        "Background task {}: {}",
        record.task_id,
        record.status.as_str()
    );
    if let Some(description) = record
        .description
        .as_deref()
        .map(str::trim)
        .filter(|description| !description.is_empty())
    {
        text.push_str(&format!("\nDescription: {description}"));
    }
    if let Some(terminal) = &record.terminal {
        if let Some(reason) = terminal
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
        {
            text.push_str(&format!("\nReason: {reason}"));
        }
        if let Some(exit_code) = terminal.exit_code {
            text.push_str(&format!("\nExit code: {exit_code}"));
        }
    }
    text.push_str(&format!("\nOutput file: {}", record.output_path));
    text.push_str(&format!("\nOutput bytes: {}", record.output_bytes));
    if record.output_truncated {
        text.push_str(" (incomplete: some output may be missing)");
    }
    text
}

pub(crate) fn status_details(record: &BackgroundTaskRecord, action: &str) -> Value {
    let terminal = record.terminal.as_ref();
    json!({
        "taskId": record.task_id.clone(),
        "action": action,
        "status": record.status.as_str(),
        "terminal": record.is_terminal(),
        "reason": terminal.and_then(|terminal| terminal.reason.clone()),
        "exitCode": terminal.and_then(|terminal| terminal.exit_code),
        "outputPath": record.output_path.clone(),
        "outputBytes": record.output_bytes,
        "outputTruncated": record.output_truncated,
    })
}

pub(crate) fn output_result(
    mut text: String,
    mut details: Value,
    record: &BackgroundTaskRecord,
) -> AgentToolResult<Value> {
    match read_output_tail(&record.output_path, OUTPUT_TAIL_BYTES) {
        Some(tail) => {
            if tail.is_empty() {
                text.push_str("\nOutput: (empty)");
            } else {
                text.push_str("\nOutput:\n");
                text.push_str(&tail);
            }
            if let Some(object) = details.as_object_mut() {
                object.insert("outputTail".to_string(), Value::String(tail));
            }
        }
        None => {
            text.push_str("\nOutput is unavailable: the output file could not be read.");
        }
    }
    text_result(text, details)
}

pub(crate) fn text_result(text: String, details: Value) -> AgentToolResult<Value> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text,
            text_signature: None,
        })],
        details,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

pub(crate) fn tool_error(message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        message: message.into(),
        name: None,
        stack: None,
    }
}
