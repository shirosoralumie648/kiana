//! 验证集成请求进行中取消时及时收尾并保护写盘状态。

use crate::common;

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::{
    HarnessOptions, create_harness, faux_text_response, faux_tool_response, run, settings_from_json,
};
use kiana_ai::providers::faux::{FauxResponseStep, faux_tool_call};
use kiana_ai::types::StopReason;
use kiana_policy::PermissionMode;
use kiana_session::agent_session::PromptOptions;
use kiana_session::integrations::commands::{
    IntegrationCommandOutcome, execute_integration_command,
};
use kiana_session::integrations::git::{GitError, GitOutput, GitRunner};
use kiana_session::integrations::ide::{
    IdeConnectionInfo, IdeDiffOutcome, IdeDiffRequest, IdeIntegration, IdeIntegrationError,
    IdeSelectionState, IdeStatus,
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const CANCEL_DEADLINE: Duration = Duration::from_secs(1);

#[derive(Default)]
struct PendingRequest {
    entered: Notify,
    exited: Notify,
    token: Mutex<Option<CancellationToken>>,
}

struct NotifyOnDrop<'a>(&'a Notify);

impl Drop for NotifyOnDrop<'_> {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

impl PendingRequest {
    async fn wait_for_cancel(&self, cancel: &CancellationToken) -> IdeIntegrationError {
        let _on_exit = NotifyOnDrop(&self.exited);
        *self.token.lock().unwrap() = Some(cancel.clone());
        self.entered.notify_one();
        cancel.cancelled().await;
        IdeIntegrationError::Cancelled
    }

    async fn assert_released(&self) {
        tokio::time::timeout(CANCEL_DEADLINE, self.exited.notified())
            .await
            .expect("Request did not release its in-flight state");
        assert!(self.token.lock().unwrap().as_ref().unwrap().is_cancelled());
    }
}

#[derive(Default)]
struct PendingIde {
    context: PendingRequest,
    diff: PendingRequest,
}

#[async_trait]
impl IdeIntegration for PendingIde {
    async fn send_turn_context_update(
        &self,
        _: bool,
        cancel: &CancellationToken,
    ) -> Result<bool, IdeIntegrationError> {
        Err(self.context.wait_for_cancel(cancel).await)
    }

    async fn open_diff(
        &self,
        _: IdeDiffRequest,
        cancel: &CancellationToken,
    ) -> Result<IdeDiffOutcome, IdeIntegrationError> {
        Err(self.diff.wait_for_cancel(cancel).await)
    }

    async fn status(&self) -> IdeStatus {
        IdeStatus::default()
    }

    async fn connect(
        &self,
        _: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError> {
        unreachable!()
    }

    async fn disconnect(&self) -> Result<bool, IdeIntegrationError> {
        unreachable!()
    }

    async fn reconnect(
        &self,
        _: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError> {
        unreachable!()
    }

    async fn request(
        &self,
        _: &str,
        _: Value,
        _: &CancellationToken,
    ) -> Result<Value, IdeIntegrationError> {
        unreachable!()
    }

    async fn selection_state(&self) -> IdeSelectionState {
        IdeSelectionState::default()
    }
}

#[tokio::test]
async fn context_update_cancels_on_session_abort() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness.set_responses(vec![faux_text_response("Unexpected model request")]);
        let ide = Arc::new(PendingIde::default());
        harness.session.set_ide_runtime(Some(ide.clone()));
        let initial_message_count = harness.session.message_count();
        let (result, ()) = tokio::time::timeout(CANCEL_DEADLINE, async {
            tokio::join!(
                harness
                    .session
                    .prompt("Cancel before dispatch".into(), PromptOptions::default()),
                async {
                    ide.context.entered.notified().await;
                    harness.session.request_abort();
                }
            )
        })
        .await
        .expect("Context update did not cancel in time");
        assert_eq!(
            result.unwrap_err().to_string(),
            "Prompt submission was cancelled"
        );
        ide.context.assert_released().await;
        assert_eq!(harness.get_pending_response_count(), 1);
        assert_eq!(harness.session.message_count(), initial_message_count);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn open_diff_cancel_releases_pending_request_and_skips_write() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        let ide = Arc::new(PendingIde::default());
        session.set_ide_runtime(Some(ide.clone()));
        let cancel = CancellationToken::new();
        let input = json!({"path": "pending/file.txt", "content": "proposed"});
        let (result, ()) = tokio::time::timeout(CANCEL_DEADLINE, async {
            tokio::join!(
                session.execute_tool_for_host("write", input.clone(), Some(cancel.clone())),
                async {
                    ide.diff.entered.notified().await;
                    cancel.cancel();
                }
            )
        })
        .await
        .expect("Open diff did not cancel in time");
        assert_eq!(result.unwrap_err().to_string(), "Operation aborted");
        ide.diff.assert_released().await;
        let pending = harness.temp_dir.path().join("pending");
        assert!(!pending.exists());

        session.set_ide_runtime(None);
        tokio::time::timeout(
            CANCEL_DEADLINE,
            session.execute_tool_for_host("write", input, None),
        )
        .await
        .expect("Retry did not acquire the file mutation lock")
        .unwrap();
        assert_eq!(
            fs::read_to_string(pending.join("file.txt")).unwrap(),
            "proposed"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn session_abort_cancels_open_diff_in_a_model_requested_edit() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "ide": {"contextSharing": {"enabled": false}}
            }))),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::Workspace);
        let path = harness.temp_dir.path().join("edited.txt");
        fs::write(&path, "original\n").unwrap();
        session
            .execute_tool_for_host("read", json!({"path": "edited.txt"}), None)
            .await
            .unwrap();
        let ide = Arc::new(PendingIde::default());
        session.set_ide_runtime(Some(ide.clone()));
        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call(
                    "edit",
                    [
                        ("path".into(), json!("edited.txt")),
                        (
                            "edits".into(),
                            json!([{"oldText": "original", "newText": "edited"}]),
                        ),
                    ]
                    .into(),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("Unexpected follow-up"),
        ]);
        let (result, ()) = tokio::time::timeout(CANCEL_DEADLINE, async {
            tokio::join!(
                session.prompt("Edit the file".into(), PromptOptions::default()),
                async {
                    ide.diff.entered.notified().await;
                    session.abort().await;
                }
            )
        })
        .await
        .expect("Session edit did not cancel in time");
        result.unwrap();
        ide.diff.assert_released().await;
        assert_eq!(fs::read_to_string(path).unwrap(), "original\n");
        assert_eq!(harness.get_pending_response_count(), 1);
        assert!(session.is_idle());
        harness.cleanup();
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn session_abort_preserves_output_and_diagnostics_from_a_running_bash_tool() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let ready = harness.temp_dir.path().join("bash-running");
        harness.set_responses(vec![faux_tool_response(
            faux_tool_call(
                "bash",
                [(
                    "command".into(),
                    json!(
                        "printf 'output before cancellation\\n'; touch bash-running; exec sleep 30"
                    ),
                )]
                .into(),
            ),
            StopReason::ToolUse,
        )]);
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                session.prompt(
                    "Run the cancellation fixture".into(),
                    PromptOptions::default()
                ),
                async {
                    while !ready.exists() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    session.abort().await;
                }
            )
        })
        .await
        .expect("Running bash tool did not settle after cancellation");
        result.unwrap();
        let result = common::get_tool_result(&harness, "bash");
        let text = result
            .content
            .iter()
            .filter_map(|item| match item {
                kiana_ai::types::UserContentBlock::Text(block) => Some(block.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(result.is_error);
        assert!(text.contains("output before cancellation"), "{text}");
        assert!(text.contains("Command aborted"), "{text}");
        harness.cleanup();
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_git_runner_reaps_the_started_process() {
    use kiana_session::integrations::git::SystemGitRunner;
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let script = temp.path().join("fake-git");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > git.pid\nexec sleep 60\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let runner = SystemGitRunner::with_program(script);
    let cancel = CancellationToken::new();
    let (result, pid) = tokio::time::timeout(CANCEL_DEADLINE, async {
        tokio::join!(runner.run(temp.path(), &["status"], 4096, &cancel), async {
            let path = temp.path().join("git.pid");
            let pid = loop {
                if let Ok(text) = fs::read_to_string(&path)
                    && let Ok(pid) = text.trim().parse::<u32>()
                {
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            cancel.cancel();
            pid
        },)
    })
    .await
    .expect("Git runner did not cancel in time");
    assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
    let alive = std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .output()
        .unwrap()
        .status
        .success();
    assert!(!alive, "Cancelled process {pid} is still alive");
}

struct ReviewGit;

#[async_trait]
impl GitRunner for ReviewGit {
    async fn run(
        &self,
        _: &Path,
        args: &[&str],
        _: usize,
        _: &CancellationToken,
    ) -> Result<GitOutput, GitError> {
        let stdout = match args {
            ["-c", "core.fsmonitor=false", "status", ..] => " M file.txt\n",
            ["rev-parse", "--verify", "--quiet", "HEAD"] => "123abcd\n",
            [
                "-c",
                "core.fsmonitor=false",
                "--literal-pathspecs",
                "diff",
                ..,
            ] => "diff --git a/file.txt b/file.txt\n-old\n+new\n",
            _ => panic!("Unexpected Git arguments: {args:?}"),
        };
        Ok(GitOutput {
            exit_code: Some(0),
            stdout: stdout.as_bytes().to_vec(),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn review_cancellation_stops_the_reviewer_without_persisting_results() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let git = harness.temp_dir.path().join(".git");
        fs::create_dir(&git).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let request = Arc::new(PendingRequest::default());
        let provider = request.clone();
        harness.set_responses(vec![FauxResponseStep::message_factory(move |input| {
            let provider = provider.clone();
            async move {
                let token = input
                    .options
                    .as_ref()
                    .and_then(|options| options.signal.as_ref())
                    .expect("The reviewer provider must receive a cancellation token");
                provider.wait_for_cancel(token).await;
                kiana_ai::providers::faux::faux_assistant_message("[]", Default::default())
            }
        })]);
        let cancel = CancellationToken::new();
        let (result, ()) = tokio::time::timeout(CANCEL_DEADLINE, async {
            tokio::join!(
                execute_integration_command(&harness.session, "/review", &ReviewGit, &cancel),
                async {
                    request.entered.notified().await;
                    cancel.cancel();
                }
            )
        })
        .await
        .expect("Review did not cancel in time");
        assert_eq!(
            result,
            IntegrationCommandOutcome::Output {
                text: "review cancelled".into(),
                exit_code: 1,
            }
        );
        request.assert_released().await;
        assert!(!harness.temp_dir.path().join(".kiana/reviews").exists());
        harness.cleanup();
    })
    .await;
}
