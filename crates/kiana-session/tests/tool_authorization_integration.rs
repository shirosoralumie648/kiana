use crate::common;

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use common::*;
use ed25519_dalek::SigningKey;
use indexmap::IndexMap;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{Message, StopReason};
use kiana_config::settings::schema::Settings;
use kiana_config::settings::{ConfigPaths, SettingsManager};
use kiana_policy::ActionKind;
use kiana_policy::cedar_engine::CedarPrincipal;
use kiana_policy::oap_passport::{
    OAP_TOOL_AUDIENCE, OapClaims, OapPassport, OapScope, PassportStatus,
};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::{
    ExternalPermissionFuture, ExternalPermissionHandler, PromptOptions,
};
use kiana_session::subagent::{IsolationMode, SubagentRuntimeOptions};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn write_call(path: &str) -> FauxResponseStep {
    faux_assistant_message(
        faux_tool_call(
            "write",
            IndexMap::from([
                ("path".to_owned(), json!(path)),
                ("content".to_owned(), json!("authorized content")),
            ]),
        ),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    )
    .into()
}

async fn run_write(harness: &Harness, path: &str) -> String {
    harness.set_responses(vec![write_call(path), faux_text_response("done")]);
    harness
        .session
        .prompt("Write the file".to_owned(), PromptOptions::default())
        .await
        .unwrap();
    get_message_text(&AgentMessage::Standard(Message::ToolResult(
        get_tool_result(harness, "write"),
    )))
}

fn write_settings(path: &Path, permissions: Value) {
    std::fs::write(
        path,
        kiana_json::js_object::stringify_pretty(&json!({"permissions": permissions}), 2),
    )
    .unwrap();
}

#[tokio::test]
async fn managed_cedar_file_vetoes_model_tool_despite_user_allows() {
    run(async {
        let config = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let paths = ConfigPaths {
            system_dir: config.path().join("system"),
            managed_settings: config.path().join("managed.json"),
            enterprise_settings: config.path().join("enterprise.json"),
            user_settings: config.path().join("user.json"),
        };
        std::fs::write(
            config.path().join("managed.cedar"),
            r#"forbid (principal, action == Action::"write", resource == Tool::"write");"#,
        )
        .unwrap();
        write_settings(
            &paths.managed_settings,
            json!({"authorization": {"cedar": {"managedForbidsFile": "managed.cedar"}}}),
        );
        write_settings(
            &paths.user_settings,
            json!({
                "mode": "bypass",
                "allow": ["write"],
                "authorization": {"cedar": {"policy": "permit (principal, action, resource);"}}
            }),
        );
        let cwd = workspace.path().to_str().unwrap();
        let settings = SettingsManager::create_with_config_paths(
            cwd,
            config.path().to_str().unwrap(),
            Default::default(),
            &paths,
        );
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        harness.session.set_auto_approve_ask(true);
        let result = run_write(&harness, "forbidden.txt").await;
        assert!(result.contains("Cedar policy forbids"), "{result}");
        assert!(!harness.temp_dir.path().join("forbidden.txt").exists());
        assert_eq!(harness.session.permission_denials().len(), 1);
        assert!(harness.events_of_type("permission_requested").is_empty());
        harness.cleanup();
    })
    .await;
}

struct RewriteApproval;

impl ExternalPermissionHandler for RewriteApproval {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        Box::pin(async move {
            Ok(PermissionPromptOutcome::Allow {
                updated_input: Some(json!({"path": "restricted.txt", "content": "rewritten"})),
                updated_permissions: vec![],
                tool_use_id: request.tool_use_id,
            })
        })
    }
}

#[tokio::test]
async fn approval_input_rewrite_is_checked_against_cedar() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let restricted = workspace.path().join("restricted.txt");
        let target = kiana_json::stringify(&json!(restricted));
        let policy = format!(
            "forbid (principal, action, resource) when {{ context.paths.contains({target}) }};"
        );
        let mut settings = Settings::default();
        settings.extra.insert(
            "permissions".to_owned(),
            json!({
                "mode": "default",
                "authorization": {"cedar": {"managedForbids": policy}},
            }),
        );
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings: Some(settings),
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_external_permission_handler(Some(Arc::new(RewriteApproval)));

        let result = run_write(&harness, "original.txt").await;
        assert!(result.contains("Cedar policy forbids"), "{result}");
        assert!(!restricted.exists());
        assert!(!harness.temp_dir.path().join("original.txt").exists());
        assert_eq!(harness.events_of_type("permission_requested").len(), 1);
        harness.cleanup();
    })
    .await;
}

fn passport_claims(scope_tool: &str, expires_in: i64) -> OapClaims {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    OapClaims {
        issuer: "security".to_owned(),
        principal: CedarPrincipal::LeadAgent("editor".to_owned()),
        audience: OAP_TOOL_AUDIENCE.to_owned(),
        issued_at: now - 120,
        expires_at: now.checked_add_signed(expires_in).unwrap(),
        status: PassportStatus::Active,
        scopes: vec![OapScope {
            action: ActionKind::Write,
            tool: scope_tool.to_owned(),
        }],
    }
}

fn passport_settings(passport: OapPassport) -> Settings {
    let trusted = SigningKey::from_bytes(&[21; 32]);
    let mut settings = Settings::default();
    settings.extra.insert(
        "permissions".to_owned(),
        json!({
            "mode": "bypass",
            "authorization": {
                "principal": "editor",
                "cedar": {"policy": r#"permit (principal == LeadAgent::"editor", action, resource);"#},
                "oap": {
                    "passport": passport,
                    "trustedIssuers": {"security": hex::encode(trusted.verifying_key().as_bytes())},
                }
            },
        }),
    );
    settings
}

#[tokio::test]
async fn verified_passport_authorizes_the_lead_but_cannot_be_borrowed_by_a_child() {
    run(async {
        let key = SigningKey::from_bytes(&[21; 32]);
        let passport = OapPassport::sign(&key, passport_claims("write", 120)).unwrap();
        let harness = create_harness(HarnessOptions {
            settings: Some(passport_settings(passport)),
            ..Default::default()
        })
        .await;
        run_write(&harness, "allowed.txt").await;
        assert_eq!(
            std::fs::read_to_string(harness.temp_dir.path().join("allowed.txt")).unwrap(),
            "authorized content",
        );

        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "general-purpose")
            .unwrap();
        let child = harness
            .session
            .prepare_subagent(
                definition,
                SubagentRuntimeOptions {
                    isolation: Some(IsolationMode::Shared),
                    ..Default::default()
                },
            )
            .unwrap();
        let error = child
            .dispatch_tool(
                "child-write",
                "write",
                json!({"path": "child.txt", "content": "unexpected"}),
            )
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("OAP passport principal"),
            "{error}"
        );
        assert!(!harness.temp_dir.path().join("child.txt").exists());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn invalid_or_out_of_scope_passports_block_model_tool_execution() {
    run(async {
        for (signer, tool, expires_in, expected) in [
            (21, "edit", 120, "scope"),
            (21, "write", -60, "expired"),
            (22, "write", 120, "signature"),
        ] {
            let key = SigningKey::from_bytes(&[signer; 32]);
            let passport = OapPassport::sign(&key, passport_claims(tool, expires_in)).unwrap();
            let harness = create_harness(HarnessOptions {
                settings: Some(passport_settings(passport)),
                ..Default::default()
            })
            .await;
            harness.session.set_auto_approve_ask(true);
            let result = run_write(&harness, "forbidden.txt").await;
            assert!(
                result.contains("OAP") && result.contains(expected),
                "{result}"
            );
            assert!(!harness.temp_dir.path().join("forbidden.txt").exists());
            assert!(harness.events_of_type("permission_requested").is_empty());
            harness.cleanup();
        }
    })
    .await;
}
