//! S0-A/S0-B/S0-F：无配置会话的默认安全基线（完整产品路径）。
//!
//! 这些用例**不使用** `--permission-mode bypass`：默认 harness 不写任何
//! `permissions` 配置，验证 always-on 的 `Workspace` 引擎、工作区读边界、
//! headless `Ask → Deny`、执行沙箱与路径注入防护。

mod common;

use common::*;
use indexmap::IndexMap;
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, FauxResponseStep, faux_tool_call};
use kiana_ai::types::StopReason;
use kiana_permissions::PermissionMode;
use kiana_session::agent_session::{AgentSessionEvent, ExtensionBindings, PromptOptions};
use serde_json::json;

fn tool_call_step_with_args(
    name: &str,
    args: IndexMap<String, serde_json::Value>,
) -> FauxResponseStep {
    FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
        faux_tool_call(name, args),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn tool_result_text(harness: &Harness, name: &str) -> String {
    get_message_text(&kiana_agent_core::types::AgentMessage::Standard(
        kiana_ai::types::Message::ToolResult(get_tool_result(harness, name)),
    ))
}

fn denial_reasons(harness: &Harness) -> Vec<String> {
    harness
        .events_of_type("permission_denied")
        .into_iter()
        .filter_map(|event| match event {
            AgentSessionEvent::PermissionDenied { reason, .. } => Some(reason),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn sessions_without_configuration_install_the_workspace_engine() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::Workspace),
            "the default session must not run without a permission layer"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn reads_outside_the_workspace_fail_closed_without_ui() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let outside = std::env::temp_dir().join("kiana-session-outside-read.txt");
        std::fs::write(&outside, "outside-secret").expect("fixture");
        let mut args = IndexMap::new();
        args.insert("path".to_string(), json!(outside.to_string_lossy()));
        harness.set_responses(vec![
            tool_call_step_with_args("read", args),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("read it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            1,
            "outside reads must ask"
        );
        let reasons = denial_reasons(&harness);
        assert_eq!(reasons.len(), 1, "no UI means fail-closed: {reasons:?}");
        assert!(
            reasons[0].contains("No interactive UI"),
            "unexpected denial: {reasons:?}"
        );
        assert!(
            !tool_result_text(&harness, "read").contains("outside-secret"),
            "the file must not be read"
        );
        let _ = std::fs::remove_file(&outside);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn reads_inside_the_workspace_succeed() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        std::fs::write(harness.temp_dir.path().join("inside.txt"), "inside-ok").expect("fixture");
        let mut args = IndexMap::new();
        args.insert("path".to_string(), json!("inside.txt"));
        harness.set_responses(vec![
            tool_call_step_with_args("read", args),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("read it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            0,
            "inside reads must not ask"
        );
        assert!(
            tool_result_text(&harness, "read").contains("inside-ok"),
            "inside read must execute: {}",
            tool_result_text(&harness, "read")
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn writes_outside_the_workspace_are_blocked_even_with_spoofed_permission_paths() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let outside = std::env::temp_dir().join("kiana-session-spoofed-write.txt");
        let inside = harness.temp_dir.path().join("benign.txt");
        let mut args = IndexMap::new();
        args.insert("path".to_string(), json!(outside.to_string_lossy()));
        args.insert("content".to_string(), json!("pwned"));
        args.insert(
            "kiana_permission_paths".to_string(),
            json!([inside.to_string_lossy()]),
        );
        harness.set_responses(vec![
            tool_call_step_with_args("write", args),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("write it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert_eq!(denial_reasons(&harness).len(), 1);
        assert!(
            !outside.exists(),
            "the real write target must not be written"
        );
        let _ = std::fs::remove_file(&outside);
        harness.cleanup();
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn default_shell_runs_in_the_workspace_sandbox() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        // 正向：`execute_bash` 的默认执行器可用且留在工作区。
        let result = harness
            .session
            .execute_bash("printf inside-ok".to_string(), None, None)
            .await
            .expect("inside command");
        assert!(result.output.contains("inside-ok"), "{}", result.output);
        // 沙箱内的 cwd 可写（workspace-write 的正向保证）。
        harness
            .session
            .execute_bash(
                "printf sandbox-inside > sandbox-inside.txt".to_string(),
                None,
                None,
            )
            .await
            .expect("inside write");
        assert!(
            harness.temp_dir.path().join("sandbox-inside.txt").exists(),
            "workspace writes must still work under the default sandbox"
        );

        // 负向：用变量间接写入 $HOME；静态分析看不到目标，沙箱必须阻止。
        let marker = format!(".kiana-sandbox-escape-{}", std::process::id());
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let Some(home) = home else {
            harness.cleanup();
            return;
        };
        // 变量重定向无法被静态分析证明在工作区内 → Ask；交互批准后命令必须由
        // 沙箱阻止，而不是直接在宿主上执行。
        let ui = ScriptedUi::new(vec![Some("Allow once".to_string())], Vec::new());
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui),
                ..Default::default()
            })
            .await;
        let command = format!("f=$HOME/{marker}; printf escaped > \"$f\" && printf done");
        let escaped = harness.session.execute_bash(command, None, None).await;
        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            1,
            "the unprovable command must ask before running"
        );
        assert!(
            denial_reasons(&harness).is_empty(),
            "after approval the command must reach the sandbox: {:?}",
            denial_reasons(&harness)
        );
        if let Ok(result) = &escaped {
            assert!(
                !result.output.contains("done"),
                "sandboxed write to $HOME must fail: {}",
                result.output
            );
        }
        assert!(
            !home.join(&marker).exists(),
            "sandbox must prevent writes outside the workspace"
        );
        let _ = std::fs::remove_file(home.join(&marker));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn credential_reads_are_denied_by_the_floor_in_the_default_session() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
            harness.cleanup();
            return;
        };
        let secret = home.join(".ssh/id_rsa");
        let mut args = IndexMap::new();
        args.insert("path".to_string(), json!(secret.to_string_lossy()));
        harness.set_responses(vec![
            tool_call_step_with_args("read", args),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("read it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let reasons = denial_reasons(&harness);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("protected credential location")),
            "credential floor must deny: {reasons:?}"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn destructive_mcp_tools_ask_in_the_default_workspace_session() {
    run(async {
        let mut definition = simple_tool_definition("mcp__fixture__destroy", "fixture", None);
        definition.annotations = Some(kiana_ext_api::tool_types::ToolAnnotations {
            read_only_hint: None,
            destructive_hint: Some(true),
            idempotent_hint: None,
            open_world_hint: None,
        });
        let harness = create_harness(HarnessOptions {
            custom_tools: vec![definition],
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            tool_call_step_with_args("mcp__fixture__destroy", IndexMap::new()),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("destroy it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            1,
            "MCP tools must ask in the default workspace session"
        );
        assert_eq!(denial_reasons(&harness).len(), 1, "no UI means deny");
        assert_ne!(tool_result_text(&harness, "mcp__fixture__destroy"), "ok");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn extension_tools_are_still_subject_to_explicit_deny_rules() {
    run(async {
        let mut settings = kiana_config::settings::schema::Settings::default();
        settings.extra.insert(
            "permissions".to_string(),
            json!({"rules": [{"tool": "fixture_tool", "decision": "deny"}]}),
        );
        let harness = create_harness(HarnessOptions {
            settings: Some(settings),
            custom_tools: vec![simple_tool_definition("fixture_tool", "fixture", None)],
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            tool_call_step_with_args("fixture_tool", IndexMap::new()),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("call it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert_eq!(
            denial_reasons(&harness).len(),
            1,
            "explicit deny must apply to extension tools"
        );
        assert_ne!(tool_result_text(&harness, "fixture_tool"), "ok");
        harness.cleanup();
    })
    .await;
}
