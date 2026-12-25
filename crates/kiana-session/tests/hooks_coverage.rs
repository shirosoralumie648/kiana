use crate::session_support;

use std::path::Path;
use std::sync::Arc;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxToolCallOptions, faux_assistant_message, faux_tool_call_with,
};
use kiana_ai::types::{Message, StopReason, ToolResultMessage};
use kiana_policy::hooks::HookEvent;
use kiana_policy::{PermissionRule, RuleDecision};
use kiana_resources::loader::{
    DefaultResourceLoader, DefaultResourceLoaderOptions, ResourceLoader,
};
use kiana_session::agent_session::{AgentSession, AgentSessionEvent, PromptOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use session_support::{
    SdkFixture, build_loader, faux_provider_factory, lock, run, sdk_fixture, settings,
    subscribe_events,
};

fn hook_settings(tool: &str, mode: &str) -> Value {
    json!({
        "permissions": {"mode": mode},
        "hooks": {
            "PreToolUse": [{"matcher": tool, "hooks": [{
                "type": "command",
                "command": "cat > pre.json; if test -f allow.json; then cat allow.json; fi",
            }]}],
            "PostToolUse": [{"matcher": tool, "hooks": [{"type": "command", "command": "cat > post.json"}]}],
            "PostToolUseFailure": [{"matcher": tool, "hooks": [{"type": "command", "command": "cat > failure.json"}]}],
        }
    })
}

async fn create_session(fixture: &SdkFixture, loader: Arc<dyn ResourceLoader>) -> AgentSession {
    create_agent_session(CreateAgentSessionOptions {
        model: fixture.model(Some("faux-1")),
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        settings_manager: Some(fixture.settings_manager.clone()),
        model_runtime: Some(fixture.model_runtime.clone()),
        resource_loader: Some(loader),
        session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
        ..Default::default()
    })
    .await
    .expect("create session")
    .session
}

async fn create_prompt_session(fixture: &SdkFixture) -> AgentSession {
    let loader = build_loader(
        &fixture.cwd,
        &fixture.agent_dir,
        &fixture.settings_manager,
        vec![faux_provider_factory(&fixture.faux)],
    )
    .await;
    create_session(fixture, loader).await
}

async fn run_model_tool(
    fixture: &SdkFixture,
    session: &AgentSession,
    tool: &str,
    args: Value,
    id: &str,
) -> ToolResultMessage {
    fixture.set_responses(vec![
        faux_assistant_message(
            faux_tool_call_with(
                tool,
                args.as_object().unwrap().clone().into_iter().collect(),
                FauxToolCallOptions {
                    id: Some(id.to_owned()),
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
    session
        .messages()
        .into_iter()
        .find_map(|message| match message {
            AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
            _ => None,
        })
        .expect("tool result")
}

fn assert_tool_hooks(fixture: &SdkFixture, session: &AgentSession, id: &str) {
    assert_eq!(
        session
            .hook_audit_records()
            .into_iter()
            .map(|record| record.event)
            .collect::<Vec<_>>(),
        vec![HookEvent::PreToolUse, HookEvent::PostToolUse]
    );
    for file in ["pre.json", "post.json"] {
        let input: Value =
            serde_json::from_slice(&std::fs::read(Path::new(&fixture.cwd).join(file)).expect(file))
                .expect("hook stdin");
        assert_eq!(input["tool_use_id"], id);
    }
}

#[tokio::test]
async fn ask_approved_call_emits_pre_tool_use() {
    run(async {
        let fixture = sdk_fixture(Some(settings(hook_settings("write", "default")))).await;
        let session = create_prompt_session(&fixture).await;
        let events = subscribe_events(&session);
        session.set_permission_rules(vec![PermissionRule::tool("write", RuleDecision::Ask)]);
        session.set_auto_approve_ask(true);
        let result = run_model_tool(
            &fixture,
            &session,
            "write",
            json!({"path": "approved.txt", "content": "approved"}),
            "ask-1",
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        assert_eq!(result.tool_call_id, "ask-1");
        let events = lock(&events);
        let pre = events
            .iter()
            .position(|event| {
                matches!(event,
                    AgentSessionEvent::HookStarted { hook_event, .. } if hook_event == "PreToolUse"
                )
            })
            .expect("pre hook");
        let requested = events
            .iter()
            .position(|event| {
                matches!(event,
                    AgentSessionEvent::PermissionRequested { tool_name, .. } if tool_name == "write"
                )
            })
            .expect("approval request");
        let approval = events
            .iter()
            .position(|event| {
                matches!(event,
                    AgentSessionEvent::PermissionDecided { tool_name, decision, .. }
                    if tool_name == "write" && decision == "allow-once"
                )
            })
            .expect("approval");
        let post = events
            .iter()
            .position(|event| {
                matches!(event,
                    AgentSessionEvent::HookStarted { hook_event, .. } if hook_event == "PostToolUse"
                )
            })
            .expect("post hook");
        assert!(pre < requested && requested < approval && approval < post);
        drop(events);
        assert_tool_hooks(&fixture, &session, "ask-1");
        assert_eq!(
            std::fs::read_to_string(Path::new(&fixture.cwd).join("approved.txt")).unwrap(),
            "approved"
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn extension_tool_emits_pre_tool_use() {
    run(async {
        let fixture = sdk_fixture(Some(settings(hook_settings("direct_target", "bypass")))).await;
        let mut grants = kiana_extensions::loader::js_host::JsHostConfig::default();
        grants.capabilities.session_mutate = true;
        kiana_extensions::loader::install_with_host_config(fixture.engine.rc(), &grants)
            .expect("loader install");
        let path = Path::new(&fixture.cwd).join("direct.ts");
        std::fs::write(&path, r#"
            export default function(kiana) {
                const parameters = {type: "object", properties: {}};
                kiana.registerTool({
                    name: "direct_target", label: "Target", description: "Direct target", parameters,
                    async execute(id) {
                        return {content: [{type: "text", text: id}], details: {}};
                    },
                });
                kiana.registerTool({
                    name: "direct_caller", label: "Caller", description: "Direct caller", parameters,
                    async execute(_id, _params, _signal, _onUpdate, ctx) {
                        const target = ctx.tools.find(tool => tool.name === "direct_target");
                        return await target.execute("extension-direct-1", {});
                    },
                });
            }
        "#).expect("extension source");
        #[allow(clippy::arc_with_non_send_sync, reason = "The loader API requires Arc and the JS runtime stays on the LocalSet")]
        let loader: Arc<dyn ResourceLoader> = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
            cwd: fixture.cwd.clone(),
            agent_dir: fixture.agent_dir.clone(),
            settings_manager: Some(fixture.settings_manager.clone()),
            additional_extension_paths: vec![path.to_string_lossy().into_owned()],
            no_skills: true,
            no_prompt_templates: true,
            no_themes: true,
            no_context_files: true,
            ..Default::default()
        }));
        loader.reload(None).await.expect("reload extensions");
        assert!(loader.get_extensions().errors.is_empty());
        let session = create_session(&fixture, loader).await;
        let runner = session.extension_runner();
        let caller = runner.get_tool_definition("direct_caller").expect("extension caller");
        let result = caller.execute.execute("outer-1", json!({}), None, None, runner.create_tool_context("outer-1", None))
            .await.expect("direct extension execution");
        assert_eq!(result.content[0], kiana_ai::types::UserContentBlock::Text(kiana_ai::types::TextContent {
            kind_text: kiana_ai::types::TextKind::Text,
            text: "extension-direct-1".to_owned(),
            text_signature: None,
        }));
        assert_tool_hooks(&fixture, &session, "extension-direct-1");
        session.dispose();
    }).await;
}

#[tokio::test]
async fn safety_floor_rejected_call_skips_hooks() {
    run(async {
        let fixture = sdk_fixture(Some(settings(hook_settings("read", "default")))).await;
        let allow = json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "allow"}});
        std::fs::write(Path::new(&fixture.cwd).join("allow.json"), kiana_json::stringify(&allow)).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let environment_file = outside.path().join(".env");
        std::fs::write(&environment_file, "FIXTURE=1").unwrap();
        let session = create_prompt_session(&fixture).await;
        let result = run_model_tool(&fixture, &session, "read", json!({"path": environment_file}), "floor-1").await;
        assert!(result.is_error);
        assert!(result.content.iter().any(|block| matches!(block,
            kiana_ai::types::UserContentBlock::Text(text)
                if text.text.contains("environment file outside the workspace")
        )), "{result:?}");
        assert!(session.hook_audit_records().is_empty());
        for file in ["pre.json", "post.json", "failure.json"] {
            assert!(!Path::new(&fixture.cwd).join(file).exists(), "{file}");
        }
        session.dispose();
    }).await;
}
