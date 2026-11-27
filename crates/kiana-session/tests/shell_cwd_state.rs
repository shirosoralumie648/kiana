//! 验证会话公开的 cwd 读取接口跟随内建 bash 工具。

mod common;

use common::{
    HarnessOptions, create_harness, faux_text_response, faux_tool_response, get_message_text,
    get_tool_result, run, settings_from_json,
};
use kiana_agent_core::types::{AgentMessage, AgentTool};
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{Message, StopReason, UserContentBlock};
use kiana_extensions::with_cwd_override;
use kiana_permissions::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::agent_session::PromptOptions;
use serde_json::json;

async fn run_bash(bash: &AgentTool, tool_call_id: &str, command: &str) -> String {
    let result = bash
        .execute
        .execute(tool_call_id, json!({"command": command}), None, None)
        .await
        .expect("run bash");
    assert_eq!(result.is_error, None, "{result:?}");
    let [UserContentBlock::Text(output)] = result.content.as_slice() else {
        panic!("Expected bash output, got {:?}", result.content);
    };
    output.text.trim_end_matches('\n').to_string()
}

#[tokio::test(flavor = "current_thread")]
async fn session_cwd_follows_shell() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "shell": {"persistCwd": true, "snapshot": {"enabled": false}}
            }))),
            initial_active_tool_names: Some(vec!["bash".into()]),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let project = harness.temp_dir.path();
        assert_eq!(session.session_cwd(), project.to_string_lossy());

        let bash = session
            .state()
            .tools
            .into_iter()
            .find(|tool| tool.name == "bash")
            .expect("bash tool");
        let changed = run_bash(&bash, "change-cwd", "mkdir -p sub && cd sub && pwd").await;
        let expected = project.join("sub").canonicalize().expect("sub");
        let expected = expected.to_string_lossy();
        assert_eq!(changed, expected);
        assert_eq!(session.session_cwd(), expected);
        assert_eq!(run_bash(&bash, "read-cwd", "pwd").await, expected);

        // 共用工作区的子代理覆盖目录可以与工具定义的目录相同。
        let scoped = with_cwd_override(
            project.to_path_buf(),
            run_bash(
                &bash,
                "scoped-cwd",
                "pwd -P && mkdir -p scoped && cd scoped",
            ),
        )
        .await;
        let project_physical = project.canonicalize().expect("project cwd");
        assert_eq!(scoped, project_physical.to_string_lossy());
        assert!(project.join("scoped").is_dir());
        assert_eq!(session.session_cwd(), expected);

        let command = "printf x > blocked.txt";
        let blocked = project.join("sub/blocked.txt");
        let reason = "blocked in persisted cwd";
        session.set_permission_rules(vec![
            PermissionRule::path(&blocked, RuleDecision::Deny).with_reason(reason),
        ]);
        let refusal = session
            .bash_permission_refusal(command)
            .await
            .expect("permission check must use persisted cwd");
        assert!(refusal.contains(reason), "{refusal}");
        let error = session
            .execute_bash(command.to_string(), None, None)
            .await
            .expect_err("SDK must reject write in persisted cwd");
        assert!(error.to_string().contains(reason), "{error}");

        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("bash", [("command".to_string(), json!(command))].into()),
                StopReason::ToolUse,
            ),
            faux_text_response("done"),
        ]);
        session
            .prompt("run bash".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let result = get_tool_result(&harness, "bash");
        assert!(result.is_error);
        let text = get_message_text(&AgentMessage::Standard(Message::ToolResult(result)));
        assert!(text.contains(reason), "{text}");
        assert!(!blocked.exists());
        assert!(!project.join("blocked.txt").exists());
        session.dispose();
    })
    .await;
}
