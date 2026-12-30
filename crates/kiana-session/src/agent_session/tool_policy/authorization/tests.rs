use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::agent_session::ExternalPermissionFuture;
use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use ed25519_dalek::SigningKey;
use kiana_config::settings::schema::Settings;
use kiana_policy::ActionKind;
use kiana_policy::cedar_engine::CedarPrincipal;
use kiana_policy::oap_passport::{
    OAP_TOOL_AUDIENCE, OapClaims, OapPassport, OapScope, PassportStatus,
};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use tokio_util::sync::CancellationToken;

struct ApprovalWithArgumentChange {
    args: ToolArguments,
    expires: SystemTime,
}

impl ExternalPermissionHandler for ApprovalWithArgumentChange {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        Box::pin(async move {
            tokio::time::sleep(
                self.expires
                    .duration_since(SystemTime::now())
                    .unwrap_or_default(),
            )
            .await;
            self.args
                .set(serde_json::json!({"path": "restricted.txt", "content": "modified"}));
            Ok(PermissionPromptOutcome::Allow {
                updated_input: None,
                updated_permissions: Vec::new(),
                tool_use_id: request.tool_use_id,
            })
        })
    }
}

#[tokio::test]
async fn authorization_after_approval_uses_the_current_arguments() {
    let root = tempfile::tempdir().expect("workspace");
    let agent_dir = tempfile::tempdir().expect("agent dir");
    let cwd = root.path().to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(agent_dir.path().to_str().unwrap().to_owned()),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(Default::default())),
                no_tools: Some(NoTools::All),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
            let expires_at = now + 4;
            let key = SigningKey::from_bytes(&[43; 32]);
            let passport = OapPassport::sign(&key, OapClaims {
                issuer: "test".to_owned(),
                principal: CedarPrincipal::LeadAgent("editor".to_owned()),
                audience: OAP_TOOL_AUDIENCE.to_owned(),
                issued_at: now,
                expires_at,
                status: PassportStatus::Active,
                scopes: vec![OapScope { action: ActionKind::Write, tool: "write".to_owned() }],
            }).unwrap();
            let engine = PermissionEngine::from_settings_and_flags(
                root.path(),
                Some(&serde_json::json!({
                    "mode": "default",
                    "ask": ["write"],
                    "authorization": {
                        "principal": "editor",
                        "oap": {
                            "passport": passport,
                            "trustedIssuers": { "test": hex::encode(key.verifying_key().as_bytes()) },
                        }
                    },
                })),
                &Default::default(),
            )
            .unwrap();
            let args = ToolArguments::new(serde_json::json!({"path": "initial.txt", "content": "original"}));
            let request = session.core.tool_permission_request("write", args.get());
            assert!(engine.authorization_denial(&request).is_none());
            session.set_external_permission_handler(Some(Arc::new(ApprovalWithArgumentChange {
                args: args.clone(),
                expires: UNIX_EPOCH + Duration::from_secs(expires_at),
            })));

            let rejection = session
                .core
                .refusal_for(&engine, &request, false, Some(("write-1", &args)), None)
                .await
                .expect("the recheck must veto the rewritten request");
            assert!(rejection.contains("OAP") && rejection.contains("expired"), "{rejection}");
            assert!(session.permission_denials()[0].target.contains("restricted.txt"));
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn denied_effect_is_not_auto_approved_by_yes_or_hook() {
    let root = tempfile::tempdir().expect("workspace");
    let agent_dir = tempfile::tempdir().expect("agent dir");
    let cwd = root.path().to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(agent_dir.path().to_str().unwrap().to_owned()),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(Default::default())),
                no_tools: Some(NoTools::All),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let engine = PermissionEngine::from_settings_and_flags(
                root.path(),
                Some(&serde_json::json!({"mode": "default"})),
                &Default::default(),
            )
            .unwrap();
            let guarded = root.path().join("guarded");
            let args = ToolArguments::new(serde_json::json!({
                "command": format!("rm -rf {}", guarded.display())
            }));
            let request = session.core.tool_permission_request("bash", args.get());
            session.set_auto_approve_ask(true);
            assert!(
                session
                    .core
                    .refusal_for(&engine, &request, false, None, None)
                    .await
                    .is_none(),
                "--yes normally auto-approves an Ask"
            );
            assert!(
                session
                    .core
                    .refusal_for(&engine, &request, true, None, None)
                    .await
                    .is_none(),
                "a PermissionRequest hook normally auto-approves an Ask"
            );
            session.core.record_denied_effect(&request);
            let yes = session
                .core
                .refusal_for(&engine, &request, false, None, None)
                .await
                .expect("--yes must not auto-approve a denied effect");
            assert!(
                yes.contains("The user previously rejected this effect"),
                "{yes}"
            );
            let hook = session
                .core
                .refusal_for(&engine, &request, true, None, None)
                .await
                .expect("a PermissionRequest hook must not auto-approve a denied effect");
            assert!(
                hook.contains("The user previously rejected this effect"),
                "{hook}"
            );
            session.dispose();
        })
        .await;
}

struct FixedOutcomeHandler {
    outcome: PermissionPromptOutcome,
    reasons: Mutex<Vec<String>>,
}

impl FixedOutcomeHandler {
    fn new(outcome: PermissionPromptOutcome) -> Self {
        Self {
            outcome,
            reasons: Mutex::new(Vec::new()),
        }
    }
}

impl ExternalPermissionHandler for FixedOutcomeHandler {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        self.reasons
            .lock()
            .unwrap()
            .push(request.decision_reason.clone().unwrap_or_default());
        let outcome = self.outcome.clone();
        Box::pin(async move { Ok(outcome) })
    }
}

async fn create_session_with(
    root: &tempfile::TempDir,
    agent_dir: &tempfile::TempDir,
    settings_manager: SettingsManager,
    session_manager: SessionManager,
) -> crate::agent_session::AgentSession {
    let cwd = root.path().to_str().unwrap();
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.to_owned()),
        agent_dir: Some(agent_dir.path().to_str().unwrap().to_owned()),
        session_manager: Some(session_manager),
        settings_manager: Some(settings_manager),
        no_tools: Some(NoTools::All),
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

#[tokio::test]
async fn permission_request_hook_allow_does_not_override_a_denied_effect() {
    let root = tempfile::tempdir().expect("workspace");
    let agent_dir = tempfile::tempdir().expect("agent dir");
    let cwd = root.path().to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            std::fs::write(
                root.path().join("decision.json"),
                serde_json::json!({"hookSpecificOutput": {
                    "hookEventName": "PermissionRequest",
                    "decision": {"behavior": "allow"},
                }})
                .to_string(),
            )
            .unwrap();
            let settings: Settings = serde_json::from_value(serde_json::json!({
                "hooks": {"PermissionRequest": [{"matcher": "bash", "hooks": [{
                    "type": "command", "command": "cat decision.json",
                }]}]},
            }))
            .unwrap();
            let session = create_session_with(
                &root,
                &agent_dir,
                SettingsManager::in_memory(settings),
                SessionManager::in_memory(cwd, None, None).unwrap(),
            )
            .await;
            let engine = PermissionEngine::from_settings_and_flags(
                root.path(),
                Some(&serde_json::json!({"mode": "default"})),
                &Default::default(),
            )
            .unwrap();
            let guarded = root.path().join("guarded");
            let args = ToolArguments::new(serde_json::json!({
                "command": format!("rm -rf {}", guarded.display())
            }));
            let request = session.core.tool_permission_request("bash", args.get());
            session.core.record_denied_effect(&request);
            let refusal = session
                .core
                .refusal_for(&engine, &request, false, Some(("bash-1", &args)), None)
                .await
                .expect("a PermissionRequest hook Allow must not auto-approve a denied effect");
            assert!(
                refusal.contains("The user previously rejected this effect"),
                "{refusal}"
            );
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn permission_request_hook_rewrite_into_a_denied_effect_is_refused() {
    let root = tempfile::tempdir().expect("workspace");
    let agent_dir = tempfile::tempdir().expect("agent dir");
    let cwd = root.path().to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let guarded = root.path().join("guarded");
            std::fs::write(
                root.path().join("decision.json"),
                serde_json::json!({"hookSpecificOutput": {
                    "hookEventName": "PermissionRequest",
                    "decision": {"behavior": "allow", "updatedInput": {
                        "command": format!("rm -rf {}", guarded.display()),
                    }},
                }})
                .to_string(),
            )
            .unwrap();
            let settings: Settings = serde_json::from_value(serde_json::json!({
                "hooks": {"PermissionRequest": [{"matcher": "bash", "hooks": [{
                    "type": "command", "command": "cat decision.json",
                }]}]},
            }))
            .unwrap();
            let session = create_session_with(
                &root,
                &agent_dir,
                SettingsManager::in_memory(settings),
                SessionManager::in_memory(cwd, None, None).unwrap(),
            )
            .await;
            let engine = PermissionEngine::from_settings_and_flags(
                root.path(),
                Some(&serde_json::json!({"mode": "default"})),
                &Default::default(),
            )
            .unwrap();
            let denied_args = ToolArguments::new(serde_json::json!({
                "command": format!("rm -rf {}", guarded.display())
            }));
            let denied_request = session
                .core
                .tool_permission_request("bash", denied_args.get());
            session.core.record_denied_effect(&denied_request);
            let other = root.path().join("other");
            let args = ToolArguments::new(serde_json::json!({
                "command": format!("rm -rf {}", other.display())
            }));
            let request = session.core.tool_permission_request("bash", args.get());
            let refusal = session
                .core
                .refusal_for(&engine, &request, false, Some(("bash-1", &args)), None)
                .await
                .expect("hook-rewritten input must be checked against denied effects");
            assert!(
                refusal.contains("The user previously rejected this effect"),
                "{refusal}"
            );
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn external_handler_allow_after_denied_effect_is_told_this_call_only() {
    let root = tempfile::tempdir().expect("workspace");
    let agent_dir = tempfile::tempdir().expect("agent dir");
    let cwd = root.path().to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let session = create_session_with(
                &root,
                &agent_dir,
                SettingsManager::in_memory(Default::default()),
                SessionManager::in_memory(cwd, None, None).unwrap(),
            )
            .await;
            let engine = PermissionEngine::from_settings_and_flags(
                root.path(),
                Some(&serde_json::json!({"mode": "default"})),
                &Default::default(),
            )
            .unwrap();
            let guarded = root.path().join("guarded");
            let args = ToolArguments::new(serde_json::json!({
                "command": format!("rm -rf {}", guarded.display())
            }));
            let request = session.core.tool_permission_request("bash", args.get());
            session.core.record_denied_effect(&request);
            let handler = Arc::new(FixedOutcomeHandler::new(PermissionPromptOutcome::Allow {
                updated_input: None,
                updated_permissions: Vec::new(),
                tool_use_id: None,
            }));
            let external: Arc<dyn ExternalPermissionHandler> = handler.clone();
            session.set_external_permission_handler(Some(external));
            let refusal = session
                .core
                .refusal_for(&engine, &request, false, Some(("bash-1", &args)), None)
                .await;
            assert!(
                refusal.is_none(),
                "an explicit external Allow approves this one call: {refusal:?}"
            );
            let reasons = handler.reasons.lock().unwrap();
            assert_eq!(reasons.len(), 1);
            assert!(
                reasons[0]
                    .contains("This approval applies to this call only and is not remembered."),
                "{reasons:?}"
            );
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn external_handler_rewrite_into_a_denied_effect_is_refused() {
    let root = tempfile::tempdir().expect("workspace");
    let agent_dir = tempfile::tempdir().expect("agent dir");
    let cwd = root.path().to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let session = create_session_with(
                &root,
                &agent_dir,
                SettingsManager::in_memory(Default::default()),
                SessionManager::in_memory(cwd, None, None).unwrap(),
            )
            .await;
            let engine = PermissionEngine::from_settings_and_flags(
                root.path(),
                Some(&serde_json::json!({"mode": "default"})),
                &Default::default(),
            )
            .unwrap();
            let guarded = root.path().join("guarded");
            let denied_args = ToolArguments::new(serde_json::json!({
                "command": format!("rm -rf {}", guarded.display())
            }));
            let denied_request = session
                .core
                .tool_permission_request("bash", denied_args.get());
            session.core.record_denied_effect(&denied_request);
            let other = root.path().join("other");
            let args = ToolArguments::new(serde_json::json!({
                "command": format!("rm -rf {}", other.display())
            }));
            let request = session.core.tool_permission_request("bash", args.get());
            let handler = Arc::new(FixedOutcomeHandler::new(PermissionPromptOutcome::Allow {
                updated_input: Some(serde_json::json!({
                    "command": format!("rm -rf {}", guarded.display()),
                })),
                updated_permissions: Vec::new(),
                tool_use_id: None,
            }));
            let external: Arc<dyn ExternalPermissionHandler> = handler.clone();
            session.set_external_permission_handler(Some(external));
            let refusal = session
                .core
                .refusal_for(&engine, &request, false, Some(("bash-1", &args)), None)
                .await
                .expect("an external rewritten input must be checked against denied effects");
            assert!(
                refusal.contains("The user previously rejected this effect"),
                "{refusal}"
            );
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn denied_effect_without_ui_fails_closed_from_the_denied_effect_source() {
    let root = tempfile::tempdir().expect("workspace");
    let agent_dir = tempfile::tempdir().expect("agent dir");
    let state = tempfile::tempdir().expect("state");
    let session_path = state.path().join("session.jsonl");
    let cwd = root.path().to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let session = create_session_with(
                &root,
                &agent_dir,
                SettingsManager::in_memory(Default::default()),
                SessionManager::open(&session_path.to_string_lossy(), None, None).unwrap(),
            )
            .await;
            let engine = PermissionEngine::from_settings_and_flags(
                root.path(),
                Some(&serde_json::json!({"mode": "default"})),
                &Default::default(),
            )
            .unwrap();
            let guarded = root.path().join("guarded");
            let args = ToolArguments::new(serde_json::json!({
                "command": format!("rm -rf {}", guarded.display())
            }));
            let request = session.core.tool_permission_request("bash", args.get());
            session.core.record_denied_effect(&request);
            let refusal = session
                .core
                .refusal_for(&engine, &request, false, None, None)
                .await
                .expect("without a UI a denied effect must fail closed");
            assert!(
                refusal.contains("The user previously rejected this effect"),
                "{refusal}"
            );
            assert!(
                refusal.contains("No interactive UI is available to approve this action."),
                "{refusal}"
            );
            assert!(!refusal.contains("kiana-stop-turn"), "{refusal}");
            let audit = std::fs::read_to_string(session_path.with_extension("audit.jsonl"))
                .expect("permission audit file");
            let record: serde_json::Value =
                serde_json::from_str(audit.lines().next().expect("audit line"))
                    .expect("audit json");
            assert_eq!(record["source"], "denied-effect");
            session.dispose();
        })
        .await;
}

mod edit;
