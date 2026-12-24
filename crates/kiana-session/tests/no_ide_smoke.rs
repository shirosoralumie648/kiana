//! 在无 IDE、无 Git 快照时经会话入口运行工具和集成命令。

use crate::common;

use std::fs;

use common::{
    HarnessOptions, create_harness, faux_text_response, faux_tool_response, get_assistant_texts,
    get_tool_result, run,
};
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::StopReason;
use kiana_policy::PermissionMode;
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session::integrations::commands::{
    IntegrationCommandOutcome, execute_integration_command,
};
use kiana_session::integrations::git::{GitError, SystemGitRunner};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn no_ide_session_turn_tools_and_commands_complete_cleanly() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        assert!(session.ide_runtime().is_none());
        assert!(session.git_status_snapshot().is_none());
        let original_prompt = session.system_prompt();
        session.set_permission_mode(PermissionMode::Workspace);

        let tool = |name, args: Value| {
            faux_tool_response(
                faux_tool_call(
                    name,
                    args.as_object().unwrap().clone().into_iter().collect(),
                ),
                StopReason::ToolUse,
            )
        };
        harness.set_responses(vec![
            tool(
                "write",
                json!({"path": "smoke.txt", "content": "original\n"}),
            ),
            tool(
                "edit",
                json!({"path": "smoke.txt", "edits": [
                    {"oldText": "original", "newText": "edited"}
                ]}),
            ),
            faux_text_response("Finished editing"),
        ]);
        session
            .prompt("Write and edit a file".into(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(
            get_assistant_texts(&harness).last().unwrap(),
            "Finished editing"
        );
        let write = get_tool_result(&harness, "write");
        assert!(!write.is_error, "{write:?}");
        assert!(write.details.as_ref().is_none_or(Value::is_null));
        let edit = get_tool_result(&harness, "edit");
        assert!(!edit.is_error, "{edit:?}");
        assert!(
            edit.details
                .as_ref()
                .and_then(|details| details.get("diffFallback"))
                .is_none()
        );
        assert_eq!(
            fs::read_to_string(harness.temp_dir.path().join("smoke.txt")).unwrap(),
            "edited\n"
        );
        assert_eq!(session.system_prompt(), original_prompt);
        assert!(!original_prompt.contains("<git_status>"));

        let runner = SystemGitRunner::default();
        let cancel = CancellationToken::new();
        let status = execute_integration_command(session, "/ide status", &runner, &cancel).await;
        assert_eq!(
            status,
            IntegrationCommandOutcome::Output {
                text: "IDE: not connected\nAvailable IDEs: none".into(),
                exit_code: 0,
            }
        );
        for command in ["/review", "/worktree list"] {
            let outcome = execute_integration_command(session, command, &runner, &cancel).await;
            assert_eq!(
                outcome,
                IntegrationCommandOutcome::Output {
                    text: GitError::NotARepository.to_string(),
                    exit_code: 1,
                },
                "{command}"
            );
        }
        assert!(harness.events_of_type("hook_notification").is_empty());
        assert!(harness.events_of_type("sandbox_degraded").is_empty());
        assert!(harness.events_of_type("permission_denied").is_empty());
        assert!(matches!(
            harness.events_of_type("agent_settled").as_slice(),
            [AgentSessionEvent::AgentSettled { aborted: false }]
        ));
        assert!(session.is_idle());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn no_ide_json_status_reports_empty_discovery() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let status = execute_integration_command(
            &harness.session,
            "/ide status --json",
            &SystemGitRunner::default(),
            &CancellationToken::new(),
        )
        .await;
        let IntegrationCommandOutcome::Output { text, exit_code: 0 } = status else {
            panic!("Unexpected IDE status: {status:?}");
        };
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({
                "connected": false, "autoConnect": true, "ide": null, "discovered": []
            })
        );
        assert!(harness.events_of_type("hook_notification").is_empty());
        harness.cleanup();
    })
    .await;
}
