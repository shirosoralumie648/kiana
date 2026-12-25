//! Exercise settings-backed model auth through both session factories.

use crate::session_support;

use std::path::Path;

use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_session::agent_session_services::{
    CreateAgentSessionFromServicesOptions, CreateAgentSessionServicesOptions,
    create_agent_session_from_services, create_agent_session_services,
};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

const ENV_KEY: &str = "KIANA_TEST_SESSION_AUTH_WIRING";
const API_KEY: &str = "settings-auth-fixture";
const PREBUILT_WARNING: &str = "prebuilt model runtime: settings env not applied to auth";

fn write_config(agent_dir: &Path) {
    std::fs::create_dir(agent_dir).expect("agent directory");
    let settings = json!({ "env": { (ENV_KEY): API_KEY } });
    std::fs::write(
        agent_dir.join("settings.json"),
        kiana_json::stringify(&settings),
    )
    .expect("settings.json");
    let models = json!({
        "providers": {
            "env-fixture": {
                "api": "openai-completions",
                "apiKey": format!("${ENV_KEY}"),
                "baseUrl": "https://example.invalid/v1",
                "models": [{
                    "id": "fixture",
                    "name": "Fixture",
                    "contextWindow": 32000,
                    "maxTokens": 1024,
                    "input": ["text"]
                }]
            }
        }
    });
    std::fs::write(
        agent_dir.join("models.json"),
        kiana_json::stringify(&models),
    )
    .expect("models.json");
}

#[tokio::test]
async fn services_build_runtime_after_env() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        assert!(std::env::var_os(ENV_KEY).is_none());
        let workspace = tempfile::tempdir().expect("workspace");
        let cwd = workspace.path().to_str().expect("Unicode cwd");
        let agent_dir = workspace.path().join("agent");
        write_config(&agent_dir);
        let agent_dir = agent_dir.to_str().expect("Unicode agent directory");

        let services = create_agent_session_services(CreateAgentSessionServicesOptions {
            cwd: cwd.into(),
            agent_dir: Some(agent_dir.into()),
            ..Default::default()
        })
        .await
        .expect("build services");
        let settings = services.settings_manager.get_global_settings();
        assert_eq!(settings.env.expect("settings env")[ENV_KEY], API_KEY);
        let auth = services
            .model_runtime
            .get_auth_for_provider("env-fixture", Default::default())
            .await
            .expect("resolve provider auth")
            .expect("runtime auth context resolves the settings-only reference");
        assert_eq!(auth.auth.api_key.as_deref(), Some(API_KEY));
        assert!(
            !services
                .diagnostics
                .iter()
                .any(|item| item.message == PREBUILT_WARNING)
        );

        let model_runtime = services.model_runtime.clone();
        let created = create_agent_session_from_services(CreateAgentSessionFromServicesOptions {
            services,
            session_manager: SessionManager::in_memory(cwd, None, None).expect("session manager"),
            session_start_event: None,
            model: None,
            thinking_level: None,
            scoped_models: Vec::new(),
            tools: None,
            exclude_tools: None,
            no_tools: None,
            custom_tools: Vec::new(),
            loop_guard: None,
            budget_config: None,
            budget_overrides: None,
            loop_guard_overrides: None,
        })
        .await
        .expect("create from services");
        assert!(
            !created
                .session
                .settings_config_diagnostics()
                .iter()
                .any(|message| message == PREBUILT_WARNING)
        );
        created.session.dispose();

        let prebuilt = create_agent_session_services(CreateAgentSessionServicesOptions {
            cwd: cwd.into(),
            agent_dir: Some(agent_dir.into()),
            model_runtime: Some(model_runtime.clone()),
            ..Default::default()
        })
        .await
        .expect("services with prebuilt runtime");
        let warnings: Vec<_> = prebuilt
            .diagnostics
            .iter()
            .filter(|item| item.message == PREBUILT_WARNING)
            .map(|item| item.kind)
            .collect();
        assert_eq!(warnings, [DiagnosticKind::Warning]);

        let direct = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.into()),
            agent_dir: Some(agent_dir.into()),
            model_runtime: Some(model_runtime),
            session_manager: Some(
                SessionManager::in_memory(cwd, None, None).expect("session manager"),
            ),
            ..Default::default()
        })
        .await
        .expect("SDK with prebuilt runtime");
        let diagnostics = direct.session.settings_config_diagnostics();
        assert_eq!(
            diagnostics
                .iter()
                .filter(|message| *message == PREBUILT_WARNING)
                .count(),
            1
        );
        direct.session.dispose();

        let direct = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.into()),
            agent_dir: Some(agent_dir.into()),
            session_manager: Some(
                SessionManager::in_memory(cwd, None, None).expect("session manager"),
            ),
            ..Default::default()
        })
        .await
        .expect("SDK with settings-built runtime");
        let auth = direct
            .session
            .model_runtime()
            .get_auth_for_provider("env-fixture", Default::default())
            .await
            .expect("resolve SDK provider auth")
            .expect("SDK runtime auth context resolves the settings-only reference");
        assert_eq!(auth.auth.api_key.as_deref(), Some(API_KEY));
        direct.session.dispose();
    })
    .await;
}
