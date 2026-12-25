use crate::session_support;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxToolCallOptions, faux_assistant_message, faux_tool_call_with,
};
use kiana_ai::types::{Message, StopReason};
use kiana_session::agent_session::PromptOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use session_support::{build_loader, faux_provider_factory, run, sdk_fixture, settings};

async fn assert_tool_use_id(command: &str, post_event: &str, failed: bool) {
    let fixture = sdk_fixture(Some(settings(json!({
        "permissions": {"mode": "bypass"},
        "hooks": {
            "PreToolUse": [{"matcher": "bash", "hooks": [{"type": "command", "command": "cat > pre.json"}]}],
            (post_event): [{"matcher": "bash", "hooks": [{"type": "command", "command": "cat > post.json"}]}],
        },
    }))))
    .await;
    let loader = build_loader(
        &fixture.cwd,
        &fixture.agent_dir,
        &fixture.settings_manager,
        vec![faux_provider_factory(&fixture.faux)],
    )
    .await;
    let session = create_agent_session(CreateAgentSessionOptions {
        model: fixture.model(Some("faux-1")),
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        model_runtime: Some(fixture.model_runtime.clone()),
        settings_manager: Some(fixture.settings_manager.clone()),
        resource_loader: Some(loader),
        session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
        ..Default::default()
    })
    .await
    .expect("create session")
    .session;
    fixture.set_responses(vec![
        faux_assistant_message(
            faux_tool_call_with(
                "bash",
                [("command".to_owned(), json!(command))]
                    .into_iter()
                    .collect(),
                FauxToolCallOptions {
                    id: Some("call_abc".to_owned()),
                },
            ),
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        )
        .into(),
        faux_assistant_message("done", Default::default()).into(),
    ]);
    session
        .prompt("run the tool".to_owned(), PromptOptions::default())
        .await
        .expect("prompt");
    let result = session
        .messages()
        .into_iter()
        .find_map(|message| match message {
            AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
            _ => None,
        })
        .expect("tool result");
    assert_eq!(result.tool_call_id, "call_abc");
    assert_eq!(result.is_error, failed, "{result:?}");
    for (file, event) in [("pre.json", "PreToolUse"), ("post.json", post_event)] {
        let input: Value = serde_json::from_slice(
            &std::fs::read(std::path::Path::new(&fixture.cwd).join(file)).expect(file),
        )
        .expect("hook stdin");
        assert_eq!(input["hook_event_name"], event);
        assert_eq!(input["tool_use_id"], result.tool_call_id);
    }
    session.dispose();
}

#[tokio::test]
async fn pre_and_post_share_tool_call_id() {
    run(assert_tool_use_id("printf success", "PostToolUse", false)).await;
}

#[tokio::test]
async fn pre_and_failed_post_share_tool_call_id() {
    run(assert_tool_use_id("exit 7", "PostToolUseFailure", true)).await;
}
