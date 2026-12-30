use super::*;

struct SharedExecutor;

impl AgentToolExecute for SharedExecutor {
    fn concurrency_safety(&self, _params: &JsonValue) -> Option<ConcurrencySafety> {
        Some(ConcurrencySafety::Shared)
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async {
            Ok(AgentToolResult {
                content: Vec::new(),
                details: JsonValue::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

#[test]
fn background_calls_are_exclusive_even_when_inner_is_shared() {
    let inner = AgentTool {
        name: "bash".to_owned(),
        label: "bash".to_owned(),
        description: "fixture".to_owned(),
        parameters: serde_json::json!({"type": "object"}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(SharedExecutor),
    };
    let wrapped = wrap_bash_background(inner, None, "parent".to_owned());
    assert_eq!(
        wrapped.concurrency_safety(&serde_json::json!({"command": "ls", "background": true})),
        ConcurrencySafety::Exclusive
    );
    assert_eq!(
        wrapped.concurrency_safety(&serde_json::json!({"command": "ls", "background": false})),
        ConcurrencySafety::Shared
    );
    assert_eq!(
        wrapped.concurrency_safety(&serde_json::json!({"command": "ls"})),
        ConcurrencySafety::Shared
    );
}

struct ControlledOutput {
    release: tokio::sync::Notify,
    starts: std::sync::atomic::AtomicUsize,
    chunks: Vec<Vec<u8>>,
}

impl kiana_ext_api::tool_result::BashOperations for ControlledOutput {
    fn exec<'a>(
        &'a self,
        _command: &'a str,
        _cwd: &'a str,
        options: kiana_ext_api::tool_result::BashExecOptions<'a>,
    ) -> BoxFuture<
        'a,
        Result<
            kiana_ext_api::tool_result::BashExecResult,
            Box<dyn std::error::Error + Send + Sync>,
        >,
    > {
        Box::pin(async move {
            self.starts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (options.on_data)(b"BEGIN\n");
            self.release.notified().await;
            for chunk in &self.chunks {
                (options.on_data)(chunk);
            }
            Ok(kiana_ext_api::tool_result::BashExecResult {
                exit_code: Some(0),
                execution_status: None,
                diagnostics: Vec::new(),
            })
        })
    }
}

#[tokio::test]
async fn promoted_controlled_bash_retains_every_byte_once() {
    use crate::background::BackgroundTaskOptions;
    use crate::background::journal::{MemoryTaskJournal, RecordingNotifier};
    use kiana_tools::bash::{BashToolOptions, create_bash_tool};
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let temp = tempfile::tempdir().expect("tempdir");
    let notifier = Arc::new(RecordingNotifier::new());
    let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
        temp.path(),
        Arc::new(MemoryTaskJournal::new()),
        notifier.clone(),
    ));
    let operations = Arc::new(ControlledOutput {
        release: tokio::sync::Notify::new(),
        starts: std::sync::atomic::AtomicUsize::new(0),
        chunks: vec![[b"tick\n".repeat(6000), b"END\n".to_vec()].concat()],
    });
    let tool = create_bash_tool(
        temp.path().to_string_lossy().into_owned(),
        Some(BashToolOptions {
            operations: Some(operations.clone()),
            ..BashToolOptions::default()
        }),
    );
    let tool = wrap_bash_background(tool, Some(manager.clone()), "session".to_owned());
    let result = tool
        .execute
        .execute(
            "controlled",
            serde_json::json!({"command":"ignored", "timeout":0.05}),
            None,
            None,
        )
        .await
        .expect("promoted");
    let task_id = result.details["taskId"].as_str().expect("task id");
    operations.release.notify_one();
    let record = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let record = manager.task(task_id).await.unwrap().unwrap();
            if record.is_terminal() && notifier.len() > 0 {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("terminal and notification");
    let mut expected = b"BEGIN\n".to_vec();
    expected.extend_from_slice(&b"tick\n".repeat(6000));
    expected.extend_from_slice(b"END\n");
    assert_eq!(std::fs::read(record.output_path).unwrap(), expected);
    assert!(!record.output_truncated);
    assert_eq!(record.status.as_str(), "completed");
    assert_eq!(operations.starts.load(Ordering::SeqCst), 1);
}

struct IgnoresCancel {
    progress: Arc<tokio::sync::Notify>,
}

impl AgentToolExecute for IgnoresCancel {
    fn execute<'a>(
        &'a self,
        _id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            if let Some(on_update) = on_update {
                on_update(AgentToolResult {
                    content: vec![kiana_ai::types::UserContentBlock::Text(
                        kiana_ai::types::TextContent {
                            kind_text: kiana_ai::types::TextKind::Text,
                            text: "partial\n".to_string(),
                            text_signature: None,
                        },
                    )],
                    details: JsonValue::Null,
                    structured_content: None,
                    usage: None,
                    is_error: None,
                    terminate: None,
                });
            }
            self.progress.notify_one();
            std::future::pending().await
        })
    }
}

#[tokio::test]
async fn forced_abort_of_snapshot_only_executor_reports_incomplete_output() {
    use crate::background::BackgroundTaskOptions;
    use crate::background::journal::{MemoryTaskJournal, RecordingNotifier};
    let temp = tempfile::tempdir().unwrap();
    let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
        temp.path(),
        Arc::new(MemoryTaskJournal::new()),
        Arc::new(RecordingNotifier::new()),
    ));
    let progress = Arc::new(tokio::sync::Notify::new());
    let tool = AgentTool {
        name: "bash".to_string(),
        label: "bash".to_string(),
        description: "fixture".to_string(),
        parameters: serde_json::json!({"type":"object", "properties":{}}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(IgnoresCancel {
            progress: progress.clone(),
        }),
    };
    let tool = wrap_bash_background(tool, Some(manager.clone()), "session".to_string());
    let started = tool
        .execute
        .execute(
            "call",
            serde_json::json!({"command":"ignored", "background":true}),
            None,
            None,
        )
        .await
        .unwrap();
    let task_id = started.details["taskId"].as_str().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), progress.notified())
        .await
        .unwrap();
    assert!(manager.cancel(task_id).await.unwrap());
    let record = manager.task(task_id).await.unwrap().unwrap();
    assert!(record.is_terminal());
    assert!(record.output_truncated);
}

#[tokio::test]
async fn background_output_counts_repeated_and_numbered_chunks_and_reports_capacity() {
    use crate::background::BackgroundTaskOptions;
    use crate::background::journal::{MemoryTaskJournal, RecordingNotifier};
    use kiana_tools::bash::{BashToolOptions, create_bash_tool};
    use std::time::Duration;

    for (chunks, limit) in [
        (vec![b"short\n".to_vec()], 1024_u64),
        (
            vec![b"same\n".to_vec(), b"same\n".to_vec(), b"same\n".to_vec()],
            1024,
        ),
        (
            (0..50)
                .map(|n| format!("line-{n:03}\n").into_bytes())
                .collect(),
            1024,
        ),
        (vec![b"abcdef".to_vec(), b"ghijkl".to_vec()], 12),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let notifier = Arc::new(RecordingNotifier::new());
        let manager = BackgroundTaskManager::new(
            BackgroundTaskOptions::new(
                temp.path(),
                Arc::new(MemoryTaskJournal::new()),
                notifier.clone(),
            )
            .with_max_output_bytes(limit),
        );
        let operations = Arc::new(ControlledOutput {
            release: tokio::sync::Notify::new(),
            starts: std::sync::atomic::AtomicUsize::new(0),
            chunks: chunks.clone(),
        });
        let tool = create_bash_tool(
            temp.path().to_string_lossy().into_owned(),
            Some(BashToolOptions {
                operations: Some(operations.clone()),
                ..BashToolOptions::default()
            }),
        );
        let tool = wrap_bash_background(tool, Some(manager.clone()), "session".to_owned());
        let started = tool
            .execute
            .execute(
                "case",
                serde_json::json!({"command":"ignored", "background":true}),
                None,
                None,
            )
            .await
            .unwrap();
        let task_id = started.details["taskId"].as_str().unwrap();
        operations.release.notify_one();
        let record = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let record = manager.task(task_id).await.unwrap().unwrap();
                if record.is_terminal() && notifier.len() > 0 {
                    break record;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let mut input = b"BEGIN\n".to_vec();
        for chunk in chunks {
            input.extend_from_slice(&chunk);
        }
        let expected = &input[..input.len().min(limit as usize)];
        assert_eq!(std::fs::read(record.output_path).unwrap(), expected);
        assert_eq!(record.output_truncated, input.len() > limit as usize);
        assert_eq!(
            operations.starts.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }
}

#[tokio::test]
async fn preview_file_failure_does_not_drop_later_raw_chunks() {
    use crate::background::BackgroundTaskOptions;
    use crate::background::journal::{MemoryTaskJournal, RecordingNotifier};
    use kiana_tools::bash::{BashToolOptions, ShellToolConfig, create_shell_tool_definition};
    use kiana_tools::definition::wrap_tool_definition;
    use std::time::Duration;

    for direct in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let notifier = Arc::new(RecordingNotifier::new());
        let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
            temp.path(),
            Arc::new(MemoryTaskJournal::new()),
            notifier.clone(),
        ));
        let operations = Arc::new(ControlledOutput {
            release: tokio::sync::Notify::new(),
            starts: std::sync::atomic::AtomicUsize::new(0),
            chunks: vec![b"tick\n".repeat(6000), b"AFTER\n".to_vec()],
        });
        // An embedded NUL causes the preview file open to fail without changing environment
        // variables or depending on host permissions; subsequent on_data calls still arrive.
        let config = ShellToolConfig {
            name: "bash".into(),
            label: "bash".into(),
            shell_name: "bash".into(),
            prompt: "$".into(),
            prompt_snippet: String::new(),
            prompt_guidelines: None,
            temp_file_prefix: "\0".into(),
        };
        let definition = create_shell_tool_definition(
            temp.path().to_string_lossy().into_owned(),
            config,
            Some(BashToolOptions {
                operations: Some(operations.clone()),
                ..BashToolOptions::default()
            }),
        );
        let tool = wrap_bash_background(
            wrap_tool_definition(definition, None),
            Some(manager.clone()),
            "session".into(),
        );
        let args = if direct {
            serde_json::json!({"command":"ignored", "background":true})
        } else {
            serde_json::json!({"command":"ignored", "timeout":0.05})
        };
        let started = tool
            .execute
            .execute("case", args, None, None)
            .await
            .unwrap();
        let task_id = started.details["taskId"].as_str().unwrap();
        operations.release.notify_one();
        let record = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let record = manager.task(task_id).await.unwrap().unwrap();
                if record.is_terminal() && notifier.len() > 0 {
                    break record;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let mut expected = b"BEGIN\n".to_vec();
        expected.extend_from_slice(&b"tick\n".repeat(6000));
        expected.extend_from_slice(b"AFTER\n");
        assert_eq!(std::fs::read(record.output_path).unwrap(), expected);
        assert!(!record.output_truncated);
        assert_eq!(record.status.as_str(), "failed");
        assert_eq!(
            operations.starts.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }
}

#[tokio::test]
async fn cancelled_background_bash_keeps_bytes_received_before_cancel() {
    use crate::background::BackgroundTaskOptions;
    use crate::background::journal::{MemoryTaskJournal, RecordingNotifier};
    use kiana_tools::bash::{BashToolOptions, create_bash_tool};
    use std::time::Duration;

    for direct in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
            temp.path(),
            Arc::new(MemoryTaskJournal::new()),
            Arc::new(RecordingNotifier::new()),
        ));
        let operations = Arc::new(ControlledOutput {
            release: tokio::sync::Notify::new(),
            starts: std::sync::atomic::AtomicUsize::new(0),
            chunks: Vec::new(),
        });
        let tool = create_bash_tool(
            temp.path().to_string_lossy().into_owned(),
            Some(BashToolOptions {
                operations: Some(operations.clone()),
                ..BashToolOptions::default()
            }),
        );
        let tool = wrap_bash_background(tool, Some(manager.clone()), "session".into());
        let args = if direct {
            serde_json::json!({"command":"ignored", "background":true})
        } else {
            serde_json::json!({"command":"ignored", "timeout":0.05})
        };
        let started = tool
            .execute
            .execute("case", args, None, None)
            .await
            .unwrap();
        let task_id = started.details["taskId"].as_str().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if manager.task(task_id).await.unwrap().unwrap().output_bytes >= 6 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(manager.cancel(task_id).await.unwrap());
        let record = manager.task(task_id).await.unwrap().unwrap();
        assert_eq!(record.status.as_str(), "cancelled");
        assert_eq!(std::fs::read(record.output_path).unwrap(), b"BEGIN\n");
        assert!(!record.output_truncated);
        assert_eq!(
            operations.starts.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }
}

#[test]
fn tests_and_builds_are_finite_but_services_are_not_inferred_to_need_review() {
    for cmd in [
        "cargo test -p ui",
        "cmake --build build",
        "python -m pytest",
        "npm run build",
    ] {
        assert!(expects_result(cmd));
    }
    for cmd in [
        "sleep 40",
        "npm run dev",
        "npm test --watch",
        "make serve",
        "cargo build && npm run dev",
        "cargo test; sleep 40",
        "cargo test\nsleep 40",
        "echo cargo test",
        "codex exec",
    ] {
        assert!(!expects_result(cmd));
    }
}

#[tokio::test]
async fn command_classification_uses_full_execution_input_not_the_identical_first_lines() {
    use crate::background::{BackgroundTaskOptions, MemoryTaskJournal, RecordingNotifier};
    let root = tempfile::tempdir().unwrap();
    let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
        root.path(),
        Arc::new(MemoryTaskJournal::new()),
        Arc::new(RecordingNotifier::new()),
    ));
    let tool = AgentTool {
        name: "bash".to_owned(),
        label: "bash".to_owned(),
        description: "fixture".to_owned(),
        parameters: serde_json::json!({"type":"object","properties":{}}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(SharedExecutor),
    };
    let wrapped = wrap_bash_background(tool, Some(manager.clone()), "session".to_owned());
    for (command, eligible) in [("cargo test", true), ("cargo test\nnpm run dev", false)] {
        let result = wrapped
            .execute
            .execute(
                "call",
                serde_json::json!({"command":command,"background":true}),
                None,
                None,
            )
            .await
            .unwrap();
        let id = result.details["taskId"].as_str().unwrap();
        let record = manager.task(id).await.unwrap().unwrap();
        assert_eq!(record.description.as_deref(), Some("cargo test"));
        assert_eq!(manager.is_test_or_build(id), eligible);
        manager.cancel(id).await.unwrap();
    }
}
