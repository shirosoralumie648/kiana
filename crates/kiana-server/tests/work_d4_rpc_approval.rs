use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, SwitchSessionOptions};
use kiana_ext_api::{BoxFuture, LocalBoxFuture};
use kiana_server::RawStdout;
use kiana_server::rpc_mode::{AgentSessionFacade, RpcServer, RpcSessionHost};
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::{ForkSessionResult, SessionReplacementResult};
use kiana_session::approval_broker::{
    ApprovalBinding, ApprovalOutcome, ApprovalRequestInput, fold_approvals, parse_decision,
};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::task::{JoinHandle, LocalSet};

#[derive(Default)]
struct CapturedOutput(Mutex<Vec<String>>);

impl RawStdout for CapturedOutput {
    fn write_raw(&self, text: &str) {
        self.0.lock().unwrap().push(text.to_string());
    }

    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn flush(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn take_over(&self) {}
}

struct SessionFacade(AgentSession);

impl AgentSessionFacade for SessionFacade {
    fn agent_session(&self) -> AgentSession {
        self.0.clone()
    }
}

struct SessionHost(Arc<dyn AgentSessionFacade>);

#[async_trait(?Send)]
impl RpcSessionHost for SessionHost {
    fn session(&self) -> Arc<dyn AgentSessionFacade> {
        Arc::clone(&self.0)
    }

    fn set_rebind_session(
        &self,
        _callback: Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>,
    ) {
    }

    async fn new_session(
        &self,
        _options: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        unreachable!()
    }

    async fn switch_session(
        &self,
        _session_path: String,
        _options: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        unreachable!()
    }

    async fn fork(
        &self,
        _entry_id: String,
        _options: Option<ForkOptions>,
    ) -> Result<ForkSessionResult, String> {
        unreachable!()
    }

    async fn dispose(&self) {
        self.0.agent_session().dispose();
    }
}

struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    server: Arc<RpcServer>,
    session: AgentSession,
    output: Arc<CapturedOutput>,
    _workspace: Workspace,
}

impl Fixture {
    async fn new() -> Self {
        let workspace =
            Workspace(std::env::temp_dir().join(format!("kiana-d4-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&workspace.0).unwrap();
        let cwd = workspace.0.to_str().unwrap();
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.into()),
            agent_dir: Some(workspace.0.join("agent").to_str().unwrap().into()),
            model_runtime: Some(model_runtime),
            session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
            settings_manager: Some(SettingsManager::in_memory(
                serde_json::from_value(json!({"continuity": false})).unwrap(),
            )),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        let output = Arc::new(CapturedOutput::default());
        let server = RpcServer::new(
            Arc::new(SessionHost(Arc::new(SessionFacade(session.clone())))),
            output.clone(),
        );
        server.rebind_session().await;
        Self {
            server,
            session,
            output,
            _workspace: workspace,
        }
    }

    async fn call(&self, command: Value) -> Value {
        let mut command = command;
        let id = uuid::Uuid::new_v4().to_string();
        command["id"] = json!(id);
        self.server
            .handle_input_line(&kiana_json::stringify(&command))
            .await;
        self.output
            .0
            .lock()
            .unwrap()
            .iter()
            .rev()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|value| value["type"] == "response" && value["id"] == id)
            .expect("RPC response")
    }

    fn start_approval(&self) -> JoinHandle<ApprovalOutcome> {
        let broker = self.session.approval_broker();
        tokio::task::spawn_local(async move {
            broker.request(ApprovalRequestInput {
                binding: ApprovalBinding {
                    work_uid: Some("work-uid-1".into()),
                    work_id: 1,
                    run_id: "run-7".into(),
                    profile_hash: None,
                },
                tool_call_id: "call-1".into(),
                tool: "bash".into(),
                prompt: "Send Authorization: Bearer header-value".into(),
                reason: "Confirm Cookie: session=cookie-value".into(),
                args: json!({"command": "run --token argument-value"}),
                resource_scope: json!({
                    "action": "Execute",
                    "command": "echo unlabelled-command-value",
                    "details": [{"Authorization": "nested-header-value", "url": "https://example.test/?token=url-value"}]
                }),
                permission_mode: "default".into(),
            }, None).await
        })
    }

    async fn pending(&self) -> Value {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let response = self.call(json!({"type": "work.approvals"})).await;
                assert_eq!(response["success"], true);
                if let Some(approval) = response["data"]["approvals"].get(0) {
                    return approval.clone();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("interactive Work approval")
    }

    async fn negotiate(&self, interactive: bool) {
        let response = self
            .call(json!({
                "type": "work.approval_capability", "interactive": interactive,
                "clientId": "Bearer client-value"
            }))
            .await;
        assert_eq!(response["success"], true);
        assert_eq!(response["data"]["interactiveApproval"], interactive);
    }
}

async fn outcome(waiter: JoinHandle<ApprovalOutcome>) -> ApprovalOutcome {
    tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("Work approval did not resolve")
        .unwrap()
}

#[tokio::test]
async fn work_d4_rpc_explicit_transport_negotiation_and_cas_decision_seq() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::new().await;
            let response = fixture.call(json!({"type": "work.approvals"})).await;
            assert_eq!(response["data"]["interactiveApproval"], false);
            let response = fixture
                .call(json!({"type": "work.approval_capability", "interactive": "true"}))
                .await;
            assert_eq!(response["success"], false);
            fixture.negotiate(true).await;
            let waiter = fixture.start_approval();
            let pending = fixture.pending().await;
            let list = fixture.call(json!({"type": "work.approvals"})).await;
            assert_eq!(list["data"]["interactiveApproval"], true);
            assert_eq!(pending["decisionSeq"], 1);
            assert_eq!(pending["bindingDigest"].as_str().unwrap().len(), 64);
            assert_eq!(pending["workUid"], "work-uid-1");

            let deny = fixture
                .call(json!({
                    "type": "work.deny", "approvalId": pending["approvalId"],
                    "expectedDecisionSeq": pending["decisionSeq"],
                    "expectedBindingDigest": pending["bindingDigest"],
                    "reason": "token=deny-value"
                }))
                .await;
            assert_eq!(deny["success"], true, "{deny}");
            assert_eq!(deny["data"]["decisionSeq"], 2);
            assert_eq!(deny["data"]["bindingDigest"], pending["bindingDigest"]);
            assert_eq!(deny["data"]["decision"]["reason"], "[REDACTED]");
            assert!(matches!(
                outcome(waiter).await,
                ApprovalOutcome::Denied { .. }
            ));
            let id = pending["approvalId"].as_str().unwrap();
            assert!(
                fixture
                    .session
                    .approval_broker()
                    .review_arguments(id)
                    .is_none()
            );
            let entries = fixture.session.session_manager().get_entries();
            let view = fold_approvals(&entries, 0)
                .pop()
                .expect("recorded approval");
            let summary = view.argument_summary.expect("durable argument summary");
            assert_eq!(summary.fields, ["command"]);
            assert_eq!(summary.field_count, 1);
            assert_eq!(
                summary.size,
                kiana_json::stringify(&json!({"command": "run --token argument-value"})).len()
            );
            let persisted = kiana_json::stringify(&json!(summary));
            assert!(!persisted.contains("argument-value"));
            let reasons = fixture.session.with_session_manager_mut(|manager| {
                manager
                    .get_entries()
                    .iter()
                    .filter_map(parse_decision)
                    .collect::<Vec<_>>()
            });
            assert_eq!(reasons[0].reason.as_deref(), Some("[REDACTED]"));
            fixture.server.shutdown_for_signal(None).await;
        })
        .await;
}

#[tokio::test]
async fn work_d4_rpc_rejects_stale_or_duplicate_work_approve_and_redacts_secrets() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::new().await;
            fixture.negotiate(true).await;
            let waiter = fixture.start_approval();
            let pending = fixture.pending().await;
            for (command, error) in [
                (
                    json!({"type": "work.approve", "expectedDecisionSeq": 2}),
                    "stale decisionSeq",
                ),
                (
                    json!({"type": "work.deny", "expectedBindingDigest": "other-binding"}),
                    "binding digest mismatch",
                ),
                (
                    json!({"type": "work.approve", "expectedDecisionSeq": null}),
                    "expectedDecisionSeq must be an unsigned integer",
                ),
            ] {
                let mut command = command;
                command["approvalId"] = pending["approvalId"].clone();
                let response = fixture.call(command).await;
                assert_eq!(response["success"], false);
                assert_eq!(response["error"], error);
                assert_eq!(fixture.pending().await, pending);
            }

            let command = json!({"type": "work.approve", "approvalId": pending["approvalId"]});
            let (first, duplicate) =
                tokio::join!(fixture.call(command.clone()), fixture.call(command));
            assert_eq!(first["success"], true, "{first}");
            assert_eq!(first["data"]["decisionSeq"], 2);
            assert_eq!(first["data"]["bindingDigest"], pending["bindingDigest"]);
            assert_eq!(duplicate["success"], false, "{duplicate}");
            assert_eq!(duplicate["error"], "Approval is no longer pending");
            assert!(matches!(
                outcome(waiter).await,
                ApprovalOutcome::Approved { .. }
            ));
            let decision_count = fixture.session.with_session_manager_mut(|manager| {
                manager
                    .get_entries()
                    .iter()
                    .filter_map(parse_decision)
                    .count()
            });
            assert_eq!(decision_count, 1);

            fixture
                .call(json!({"type": "work.approvals", "includeDecided": true}))
                .await;
            fixture.call(json!({"type": "get_entries"})).await;
            fixture.call(json!({"type": "get_tree"})).await;
            let wire = fixture.output.0.lock().unwrap().join("");
            for forbidden in [
                "Authorization",
                "Bearer",
                "Cookie",
                "token=",
                "header-value",
                "cookie-value",
                "argument-value",
                "unlabelled-command-value",
                "url-value",
                "client-value",
            ] {
                assert!(!wire.contains(forbidden), "Leaked {forbidden}: {wire}");
            }
            assert!(wire.contains("[REDACTED]"));
            fixture.server.shutdown_for_signal(None).await;
        })
        .await;
}

#[tokio::test]
async fn work_d4_headless_never_hangs_without_interactive_approval_transport() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::new().await;
            let response = fixture.call(json!({"type": "work.approvals"})).await;
            assert_eq!(response["data"]["interactiveApproval"], false);
            assert!(matches!(
                outcome(fixture.start_approval()).await,
                ApprovalOutcome::Denied { .. }
            ));

            fixture.negotiate(true).await;
            let waiter = fixture.start_approval();
            fixture.pending().await;
            fixture.negotiate(false).await;
            assert!(matches!(
                outcome(waiter).await,
                ApprovalOutcome::Denied { .. }
            ));
            let list = fixture
                .call(json!({"type": "work.approvals", "includeDecided": true}))
                .await;
            assert_eq!(list["data"]["interactiveApproval"], false);
            let approvals = list["data"]["approvals"].as_array().unwrap();
            assert_eq!(approvals.len(), 2);
            assert!(
                approvals
                    .iter()
                    .all(|approval| approval["status"] == "denied")
            );
            let output = fixture.output.0.lock().unwrap().join("");
            assert_eq!(
                output.matches("\"type\":\"permission_requested\"").count(),
                1
            );
            assert!(!output.contains("extension_ui_request"));
            fixture.server.shutdown_for_signal(None).await;
        })
        .await;
}
