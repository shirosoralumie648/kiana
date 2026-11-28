mod session_support;

use std::path::Path;
use std::sync::{Arc, Mutex};

use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;
use session_support::{build_loader, faux_provider_factory, lock, run, sdk_fixture, settings};

#[tokio::test]
async fn hook_started_carries_status_message() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "hooks": {"UserPromptSubmit": [{"hooks": [{
                "type": "command",
                "command": "touch lint-finished",
                "statusMessage": "running linters",
            }]}]}
        })))).await;
        let loader = build_loader(
            &fixture.cwd,
            &fixture.agent_dir,
            &fixture.settings_manager,
            vec![faux_provider_factory(&fixture.faux)],
        ).await;
        let session = create_agent_session(CreateAgentSessionOptions {
            model: fixture.model(Some("faux-1")),
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            settings_manager: Some(fixture.settings_manager.clone()),
            model_runtime: Some(fixture.model_runtime.clone()),
            resource_loader: Some(loader),
            session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
            ..Default::default()
        }).await.expect("create session").session;
        let marker = Path::new(&fixture.cwd).join("lint-finished");
        let events = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&events);
        let _unsubscribe = session.subscribe(Arc::new(move |event| {
            if matches!(event, AgentSessionEvent::HookStarted { .. } | AgentSessionEvent::HookFinished { .. }) {
                let wire = kiana_json::stringify(&serde_json::to_value(event).expect("event JSON"));
                lock(&captured).push((wire, marker.exists()));
            }
        }));
        fixture.set_responses(vec![kiana_ai::providers::faux::faux_assistant_message("done", Default::default()).into()]);
        session.prompt("lint".to_owned(), PromptOptions::default()).await.expect("prompt");
        assert_eq!(*lock(&events), vec![
            (r#"{"type":"hook_started","hookEvent":"UserPromptSubmit","statusMessage":"running linters"}"#.to_owned(), false),
            (r#"{"type":"hook_finished","hookEvent":"UserPromptSubmit"}"#.to_owned(), true),
        ]);
        session.dispose();
    }).await;
}
