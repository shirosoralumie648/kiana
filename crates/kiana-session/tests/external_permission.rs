mod session_support;

use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_ai::models::provider::ProviderStreams;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, RegisterFauxProviderOptions, create_faux_core,
    faux_assistant_message,
};
use kiana_ai::types::{AssistantContentBlock, StopReason, ToolCall};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::composer::ProviderConfigInput;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_headless_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_permissions::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::agent_session::{
    AgentSession, ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use session_support::{SdkFixture, lock};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

async fn fixture() -> SdkFixture {
    let engine = session_support::install_engine();
    let temp_dir = tempfile::tempdir().unwrap();
    let cwd = temp_dir.path().to_str().unwrap().to_string();
    let agent_dir = temp_dir.path().join("agent");
    std::fs::create_dir(&agent_dir).unwrap();
    let agent_dir = agent_dir.to_str().unwrap().to_string();
    let faux = create_faux_core(RegisterFauxProviderOptions::default());
    let model = faux.get_model(None).unwrap();
    let auth_storage = AuthStorage::in_memory(Default::default());
    let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(auth_storage.clone())),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let streams = faux.clone();
    model_runtime
        .register_provider(
            faux.provider(),
            ProviderConfigInput {
                base_url: Some(model.base_url.clone()),
                api: Some(faux.api().into()),
                api_key: Some("fixture-key".into()),
                stream_simple: Some(Arc::new(move |model, context, options| {
                    streams.stream_simple(model, context, options)
                })),
                ..Default::default()
            },
        )
        .unwrap();
    SdkFixture {
        engine,
        temp_dir,
        cwd,
        agent_dir,
        models: faux.models().to_vec(),
        faux,
        model_runtime,
        settings_manager: SettingsManager::in_memory(Default::default()),
        auth_storage,
    }
}

async fn session(fixture: &SdkFixture) -> AgentSession {
    let created = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        model_runtime: Some(fixture.model_runtime.clone()),
        model: fixture.model(None),
        settings_manager: Some(fixture.settings_manager.clone()),
        session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
        ..Default::default()
    })
    .await
    .unwrap();
    created.session.set_permission_mode(PermissionMode::Default);
    created.session.begin_invocation();
    created.session
}

struct FixedHandler {
    requests: Mutex<Vec<PermissionPromptRequest>>,
    answer: Result<PermissionPromptOutcome, ExternalPermissionError>,
}

impl FixedHandler {
    fn new(answer: Result<PermissionPromptOutcome, ExternalPermissionError>) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            answer,
        })
    }
}

impl ExternalPermissionHandler for FixedHandler {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        lock(&self.requests).push(request);
        Box::pin(async { self.answer.clone() })
    }
}

fn tool_call(id: &str, name: &str, args: Value) -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: serde_json::from_value(args).unwrap(),
        ..Default::default()
    })
}

fn tool_response(calls: Vec<AssistantContentBlock>) -> FauxResponseStep {
    faux_assistant_message(
        calls,
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    )
    .into()
}

fn write_input(path: &str, content: &str) -> Value {
    json!({"path": path, "content": content})
}

fn write_turn(fixture: &SdkFixture, input: Value) {
    fixture.set_responses(vec![
        tool_response(vec![tool_call("write-1", "write", input)]),
        faux_assistant_message("done", Default::default()).into(),
    ]);
}

async fn prompt(session: &AgentSession) {
    tokio::time::timeout(
        Duration::from_secs(10),
        session.prompt("Write the file".into(), Default::default()),
    )
    .await
    .expect("permission flow completed")
    .expect("session ran");
}

#[tokio::test]
async fn external_permission_allow_with_updated_input_and_precedence_over_auto_approve() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        session.set_auto_approve_ask(true);
        let original = write_input("a.txt", "old");
        let updated = write_input("b.txt", "new");
        let handler = FixedHandler::new(Ok(PermissionPromptOutcome::Allow {
            updated_input: Some(updated),
            updated_permissions: Vec::new(),
            tool_use_id: None,
        }));
        session.set_external_permission_handler(Some(handler.clone()));
        write_turn(&fixture, original.clone());
        prompt(&session).await;

        {
            let requests = lock(&handler.requests);
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].tool_name, "write");
            assert_eq!(requests[0].input, original);
            assert_eq!(requests[0].tool_use_id.as_deref(), Some("write-1"));
            assert!(requests[0].decision_reason.is_some());
        }
        let cwd = std::path::Path::new(&fixture.cwd);
        assert!(!cwd.join("a.txt").exists());
        assert_eq!(fs::read_to_string(cwd.join("b.txt")).unwrap(), "new");
        assert!(session.permission_denials().is_empty());

        session.begin_invocation();
        session.add_permission_rules([PermissionRule::PathPrefix {
            prefix: cwd.join("b.txt"),
            actions: None,
            decision: RuleDecision::Deny,
            reason: Some("rewritten path blocked".into()),
        }]);
        write_turn(&fixture, write_input("a.txt", "other"));
        prompt(&session).await;
        assert_eq!(lock(&handler.requests).len(), 2);
        assert_eq!(session.permission_denials().len(), 1);
        assert_eq!(
            session.permission_denials()[0].reason,
            "rewritten path blocked"
        );
        assert!(!cwd.join("a.txt").exists());
        assert_eq!(fs::read_to_string(cwd.join("b.txt")).unwrap(), "new");
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn external_permission_deny_with_interrupt_aborts_turn_and_records_denial() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        session.add_permission_rules([PermissionRule::Tool {
            pattern: "read".into(),
            decision: RuleDecision::Deny,
            reason: Some("rule denied read".into()),
        }]);
        let handler = FixedHandler::new(Ok(PermissionPromptOutcome::Deny {
            message: "not allowed".into(),
            interrupt: true,
            tool_use_id: None,
        }));
        session.set_external_permission_handler(Some(handler.clone()));
        let cwd = std::path::Path::new(&fixture.cwd);
        let path = json!({"path": "protected.txt"});
        fixture.set_responses(vec![
            tool_response(vec![
                tool_call("read-1", "read", path.clone()),
                tool_call("read-2", "read", path),
                tool_call("write-1", "write", write_input("a.txt", "old")),
            ]),
            faux_assistant_message("Unexpected extra request", Default::default()).into(),
        ]);

        prompt(&session).await;
        assert_eq!(fixture.faux.state().call_count(), 1);
        assert_eq!(lock(&handler.requests).len(), 1);
        assert!(!cwd.join("a.txt").exists());
        let denials = session.permission_denials();
        assert_eq!(denials.len(), 2);
        assert_eq!(denials[0].tool_name, "read");
        assert_eq!(denials[0].reason, "rule denied read");
        assert_eq!(
            denials[0].target,
            cwd.join("protected.txt").to_str().unwrap()
        );
        assert_eq!(denials[1].tool_name, "write");
        assert_eq!(denials[1].reason, "not allowed");
        assert_eq!(denials[1].target, cwd.join("a.txt").to_str().unwrap());
        session.begin_invocation();
        assert!(session.permission_denials().is_empty());
        session.dispose();
    })
    .await;
}

#[derive(Default)]
struct PendingHandler {
    started: Notify,
    cancel: Mutex<Option<CancellationToken>>,
}

impl ExternalPermissionHandler for PendingHandler {
    fn decide(
        &self,
        _request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        *lock(&self.cancel) = Some(cancel.clone());
        self.started.notify_one();
        Box::pin(async move {
            cancel.cancelled().await;
            Ok(PermissionPromptOutcome::Allow {
                updated_input: None,
                updated_permissions: Vec::new(),
                tool_use_id: None,
            })
        })
    }
}

#[tokio::test]
async fn external_permission_abort_race_returns_exact_reason() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        let handler = Arc::new(PendingHandler::default());
        session.set_external_permission_handler(Some(handler.clone()));
        write_turn(&fixture, write_input("a.txt", "old"));

        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(prompt(&session), async {
                handler.started.notified().await;
                session.request_abort();
            });
        })
        .await
        .expect("aborted permission flow completed");
        assert!(lock(&handler.cancel).as_ref().unwrap().is_cancelled());
        assert_eq!(fixture.faux.state().call_count(), 1);
        assert!(!std::path::Path::new(&fixture.cwd).join("a.txt").exists());
        let denials = session.permission_denials();
        assert_eq!(denials.len(), 1);
        assert_eq!(denials[0].reason, "Permission prompt was aborted.");
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn external_permission_headless_no_ui_denial_exact_suffix() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        write_turn(&fixture, write_input("a.txt", "old"));
        prompt(&session).await;
        let denials = session.permission_denials();
        assert_eq!(denials.len(), 1);
        assert_eq!(denials[0].tool_name, "write");
        assert_eq!(denials[0].target, "");
        assert!(
            denials[0]
                .reason
                .ends_with(" No interactive UI is available to approve this action.")
        );
        assert!(!std::path::Path::new(&fixture.cwd).join("a.txt").exists());

        for (error, reason) in [
            (
                ExternalPermissionError::RequestFailed("invalid JSON".into()),
                "Tool permission request failed: invalid JSON",
            ),
            (
                ExternalPermissionError::InvalidResult("Invalid permission output.".into()),
                "Invalid permission output.",
            ),
        ] {
            session.begin_invocation();
            session.set_external_permission_handler(Some(FixedHandler::new(Err(error))));
            write_turn(&fixture, write_input("a.txt", "old"));
            prompt(&session).await;
            let denials = session.permission_denials();
            assert_eq!(denials.len(), 1);
            assert_eq!(denials[0].reason, reason);
            assert!(!std::path::Path::new(&fixture.cwd).join("a.txt").exists());
        }
        session.dispose();
    })
    .await;
}
