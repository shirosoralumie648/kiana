use super::*;
use crate::background::journal::BackgroundTaskStatus;
use crate::background::{BackgroundTaskContext, BackgroundTaskOutput, TaskOutputHandle};
use kiana_agent_core::types::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn text_result(text: &str) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.to_string(),
            text_signature: None,
        })],
        details: JsonValue::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

struct NonZeroExit;

impl AgentToolExecute for NonZeroExit {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            if let Some(on_update) = on_update {
                on_update(text_result("partial\n"));
            }
            let mut result = text_result("partial\nboom\n");
            result.structured_content = Some(json!({"exit_code": 3}));
            result.is_error = Some(true);
            Ok(result)
        })
    }
}

struct WaitForCancel;

impl AgentToolExecute for WaitForCancel {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            if let Some(on_update) = on_update {
                on_update(text_result("partial\n"));
            }
            let token = signal
                .expect("background runs always pass a signal")
                .clone();
            token.cancelled().await;
            Err(AgentToolError {
                message: "aborted".to_string(),
                name: None,
                stack: None,
            })
        })
    }
}

struct ProgressThenError;

impl AgentToolExecute for ProgressThenError {
    fn execute<'a>(
        &'a self,
        _id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            if let Some(on_update) = on_update {
                on_update(text_result("partial\n"));
            }
            Err(AgentToolError {
                message: "fixture failed".to_string(),
                name: None,
                stack: None,
            })
        })
    }
}

#[tokio::test]
async fn failed_executor_keeps_preview_and_reports_incomplete_output() {
    let temp = tempfile::tempdir().unwrap();
    let (context, path) = context(temp.path(), CancellationToken::new());
    let output = context.output.clone();
    let outcome = run_background_bash(
        Arc::new(ProgressThenError),
        "call".to_owned(),
        JsonValue::Null,
        context,
        None,
    )
    .await;
    assert_eq!(outcome.status, BackgroundTaskStatus::Failed);
    assert_eq!(outcome.reason.as_deref(), Some("fixture failed"));
    assert_eq!(std::fs::read(path).unwrap(), b"partial\n");
    assert!(output.is_truncated());
}

fn context(
    dir: &std::path::Path,
    cancel: CancellationToken,
) -> (BackgroundTaskContext, std::path::PathBuf) {
    let path = dir.join("task.output");
    let output = BackgroundTaskOutput::open(&path, 1024 * 1024).expect("open output");
    (
        BackgroundTaskContext {
            task_id: "task".to_string(),
            cancel,
            output: TaskOutputHandle::from_output(output),
            acceptance_criteria: Vec::new(),
            workdir: dir.to_path_buf(),
        },
        path,
    )
}

#[tokio::test]
async fn nonzero_exit_uses_a_short_reason_and_keeps_output_in_the_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (context, path) = context(temp.path(), CancellationToken::new());
    let outcome = run_background_bash(
        Arc::new(NonZeroExit),
        "call".to_string(),
        JsonValue::Null,
        context,
        None,
    )
    .await;

    assert_eq!(outcome.status, BackgroundTaskStatus::Failed);
    assert_eq!(
        outcome.reason.as_deref(),
        Some("Command exited with code 3"),
        "reason must not be the whole command output"
    );
    assert_eq!(outcome.exit_code, Some(3));
    let written = std::fs::read_to_string(&path).expect("read output");
    assert!(written.contains("boom"), "{written:?}");
}

#[tokio::test]
async fn cancellation_reaches_the_underlying_tool() {
    let temp = tempfile::tempdir().expect("tempdir");
    let cancel = CancellationToken::new();
    let (context, path) = context(temp.path(), cancel.clone());
    let output = context.output.clone();
    let run = tokio::spawn(run_background_bash(
        Arc::new(WaitForCancel),
        "call".to_string(),
        JsonValue::Null,
        context,
        None,
    ));
    tokio::time::sleep(Duration::from_millis(20)).await;
    cancel.cancel();
    let outcome = tokio::time::timeout(Duration::from_secs(2), run)
        .await
        .expect("cancel must unblock the tool")
        .expect("join");
    assert_eq!(outcome.status, BackgroundTaskStatus::Cancelled);
    assert_eq!(outcome.reason.as_deref(), Some("cancelled"));
    assert_eq!(std::fs::read(path).unwrap(), b"partial\n");
    assert!(output.is_truncated());
}
