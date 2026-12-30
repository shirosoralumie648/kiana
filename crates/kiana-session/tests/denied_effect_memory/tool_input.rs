//! 直接走 Agent 的工具管线，启用生产内置的 MCP 监听器，无需请求模型。

use std::path::Path;
use std::time::Duration;

use kiana_agent_core::agent_loop::{RunToolCallOptions, run_tool_call};
use kiana_agent_core::types::AgentToolCallOutcome;
use kiana_ai::types::ToolCall;
use kiana_config::settings::SettingsManager;
use kiana_ext_api::events::ToolCallEvent;
use kiana_ext_api::types::ExtensionMode;
use kiana_ext_api::ui::PermissionCardChoice;
use kiana_extensions::builtins::create_mcp_extension;
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::agent_session::AgentSession;
use kiana_session::continuity::{ContinuityOptions, tool_result_text};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use kiana_test_support::temp::TempProject;
use kiana_tools::index::{create_all_tools, create_apply_patch_tool};
use serde_json::{Value, json};

use super::CardUi;
use crate::common::strip_elapsed_note;
use crate::session_support::{build_loader, install_engine, run, settings};

async fn session(project: &TempProject) -> AgentSession {
    let cwd = project
        .project_dir()
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let agent_dir = project.agent_dir().to_string_lossy().into_owned();
    let settings_manager = SettingsManager::in_memory(settings(json!({
        "shell": {"snapshot": {"enabled": false}, "login": false}
    })));
    let loader = build_loader(
        &cwd,
        &agent_dir,
        &settings_manager,
        vec![create_mcp_extension(Default::default())],
    )
    .await;
    let session = create_agent_session(CreateAgentSessionOptions {
        session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
        cwd: Some(cwd),
        agent_dir: Some(agent_dir),
        settings_manager: Some(settings_manager),
        resource_loader: Some(loader),
        continuity: Some(ContinuityOptions {
            checkpoints: false,
            background: true,
            ..ContinuityOptions::checkpoints_only(project.join_str("state"))
        }),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    assert!(session.extension_runner().has_handlers("tool_call"));
    session.set_permission_mode(PermissionMode::Default);
    session
}

async fn call(session: &AgentSession, id: &str, name: &str, args: Value) -> AgentToolCallOutcome {
    let agent = session.agent();
    run_tool_call(
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: serde_json::from_value(args).unwrap(),
            ..Default::default()
        },
        RunToolCallOptions {
            tools: agent.tools(),
            assistant_message: Default::default(),
            context: Default::default(),
            signal: None,
            on_update: None,
            before_tool_call: Some(agent.before_tool_call().unwrap()),
            after_tool_call: agent.after_tool_call(),
        },
    )
    .await
}

#[tokio::test]
async fn shell_runs_in_the_directory_shown_on_the_approval_card() {
    run(async {
        let _engine = install_engine();
        let project = TempProject::new();
        project.write_project_file("sub/marker", "sub");
        let session = session(&project).await;
        session.set_permission_rules(vec![PermissionRule::tool("bash", RuleDecision::Ask)]);
        let ui = CardUi::new(vec![Some(PermissionCardChoice::AllowOnce)]);
        session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
        let outcome = call(
            &session,
            "cwd",
            "bash",
            json!({"command":"pwd", "workdir":"sub"}),
        )
        .await;
        assert!(!outcome.is_error, "{outcome:?}");
        let output = strip_elapsed_note(&tool_result_text(&outcome.result.content));
        let sub = project.project_dir().join("sub").canonicalize().unwrap();
        assert_eq!(Path::new(output.trim()), sub);
        assert_eq!(ui.calls(), 1);
        let cards = ui.seen.lock().unwrap();
        assert_eq!(cards[0].args["workdir"], "sub");
        assert_eq!(Path::new(&cards[0].cwd), sub);
        drop(cards);
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn builtin_listener_preserves_background_and_read_range() {
    run(async {
        let _engine = install_engine();
        let project = TempProject::new();
        let line = format!("{}needle{}", "a".repeat(100), "b".repeat(500));
        project.write_project_file("line.txt", format!("{line}\n"));
        let session = session(&project).await;
        session.set_permission_rules(vec![
            PermissionRule::tool("bash", RuleDecision::Allow),
            PermissionRule::tool("read", RuleDecision::Allow),
        ]);
        let background = call(
            &session,
            "bg",
            "bash",
            json!({"command":"pwd", "background":true}),
        )
        .await;
        assert!(!background.is_error, "{background:?}");
        let id = background.result.details["taskId"]
            .as_str()
            .expect("task id");
        let manager = session.background_task_manager().unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let record = manager.task(id).await.unwrap().unwrap();
                if record.is_terminal() {
                    assert_eq!(record.status.as_str(), "completed", "{record:?}");
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("background pwd did not complete");
        let version = format!(
            "{:016x}",
            kiana_tools::read::fingerprint_bytes(line.as_bytes())
        );
        let read = call(
            &session,
            "slice",
            "read",
            json!({
                "path":"line.txt", "offset":1, "limit":1,
                "byteStart":100, "byteEnd":106, "previewVersion":version
            }),
        )
        .await;
        assert!(!read.is_error, "{read:?}");
        let text = tool_result_text(&read.result.content);
        assert!(
            text.contains("hit 100..106") && text.contains("needle"),
            "{text}"
        );
        let pages = call(
            &session,
            "pages",
            "read",
            json!({"path":"line.txt", "pages":"3"}),
        )
        .await;
        assert!(pages.is_error, "{pages:?}");
        assert!(
            tool_result_text(&pages.result.content)
                .contains("pages is only supported for PDF files")
        );
        session.dispose();
    })
    .await;
}

fn sample(schema: &Value) -> Value {
    if let Some(first) = schema["enum"].get(0) {
        return first.clone();
    }
    if let Some(first) = schema["anyOf"].get(0).or_else(|| schema["oneOf"].get(0)) {
        return sample(first);
    }
    match schema["type"].as_str() {
        Some("object") => Value::Object(
            schema["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(key, field)| (key.clone(), sample(field)))
                .collect(),
        ),
        Some("array") => json!([sample(&schema["items"])]),
        Some("boolean") => json!(true),
        Some("number" | "integer") => json!(1),
        Some("string") => json!("sample"),
        Some("null") => Value::Null,
        _ => json!({"untyped":true}),
    }
}

#[tokio::test]
async fn every_builtin_parameter_survives_tool_call_dispatch() {
    run(async {
        let _engine = install_engine();
        let project = TempProject::new();
        let session = session(&project).await;
        let runner = session.extension_runner();
        let cwd = session.cwd().to_string_lossy().into_owned();
        let mut tools = create_all_tools(cwd.clone(), None)
            .into_values()
            .chain([create_apply_patch_tool(cwd, None)])
            .map(|tool| (tool.name, tool.parameters))
            .collect::<std::collections::BTreeMap<_, _>>();
        // 会话还会增加工具并扩充部分声明（如 bash.background）。
        tools.extend(
            session
                .agent()
                .tools()
                .into_iter()
                .map(|tool| (tool.name, tool.parameters)),
        );
        assert!(tools["bash"]["properties"]["background"].is_object());
        assert_eq!(tools["bash"]["properties"]["purpose"]["type"], "string");
        assert_eq!(tools["bash"]["required"], json!(["command"]));
        for (name, schema) in tools {
            let mut input = sample(&schema);
            input["future"] = json!({"nested":[null, 1, true]});
            if name == "edit" {
                input["edits"][0]["futureEditField"] = json!(true);
            }
            let mut event: ToolCallEvent = serde_json::from_value(json!({
                "type": "tool_call", "toolCallId": "all", "toolName": name, "input": input
            }))
            .unwrap();
            assert!(runner.emit_tool_call(&mut event).await.unwrap().is_none());
            assert_eq!(
                serde_json::to_value(event).unwrap()["input"],
                input,
                "{}",
                name
            );
        }
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn bash_purpose_neither_grants_a_write_nor_changes_the_users_feedback() {
    run(async {
        let _engine = install_engine();
        let project = TempProject::new();
        let session = session(&project).await;
        let reason = "  先读一下\n  保留原文件  ";
        let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject {
            reason: Some(reason.to_string()),
        })]);
        session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
        session.set_permission_mode(PermissionMode::ReadOnly);
        let outcome = call(
            &session,
            "write",
            "bash",
            json!({
                "command":"echo changed > untouched.txt","purpose":"只是查看"
            }),
        )
        .await;
        assert!(outcome.is_error);
        assert!(!project.project_dir().join("untouched.txt").exists());
        assert_eq!(ui.calls(), 0);

        session.set_permission_mode(PermissionMode::Default);
        session.set_permission_rules(vec![PermissionRule::tool("bash", RuleDecision::Ask)]);
        let outcome = call(
            &session,
            "ask",
            "bash",
            json!({
                "command":"pwd","purpose":"检查当前工作目录"
            }),
        )
        .await;
        assert!(outcome.is_error);
        assert_eq!(ui.calls(), 1);
        let result = tool_result_text(&outcome.result.content);
        assert!(
            result.contains(&format!("Permission denied by the user: {reason}\n")),
            "{result}"
        );
        let cards = ui.seen.lock().unwrap();
        assert_eq!(cards[0].args["purpose"], "检查当前工作目录");
        assert!(!cards[0].decision_reason.contains("检查当前工作目录"));
        drop(cards);
        session.dispose();
    })
    .await;
}
