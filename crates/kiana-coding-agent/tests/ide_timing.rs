use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use kiana_coding_agent::ide::protocol::NotificationSink;
use kiana_coding_agent::ide::{DiscoveredIde, IdeConnector, IdeError, IdeRuntime, IdeTransport};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_session::AgentSession;
use kiana_session::integrations::commands::{
    IntegrationCommandOutcome, execute_integration_command,
};
use kiana_session::integrations::git::SystemGitRunner;
use kiana_session::integrations::ide::IdeIntegration;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeIde(AtomicUsize);

struct Connector(Arc<FakeIde>);

#[async_trait]
impl IdeConnector for Connector {
    async fn connect(
        &self,
        _: &DiscoveredIde,
        _: NotificationSink,
    ) -> Result<Arc<dyn IdeTransport>, IdeError> {
        Ok(self.0.clone())
    }
}

#[async_trait]
impl IdeTransport for FakeIde {
    async fn request(&self, method: &str, _: Value, _: Duration) -> Result<Value, IdeError> {
        assert_eq!(method, "initialize");
        Ok(json!({"protocolVersion": "2024-11-05"}))
    }

    async fn notify(&self, method: &str, _: Value) -> Result<(), IdeError> {
        if method == "ide/contextUpdate" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[tokio::test]
async fn empty_lockfile_directory_completes_startup_probe_under_200_ms() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = IdeRuntime::new(dir.path(), dir.path(), Default::default());
    let start = Instant::now();
    let result = runtime
        .auto_connect(&CancellationToken::new())
        .await
        .unwrap();
    let elapsed = start.elapsed();
    assert!(result.is_none());
    assert!(elapsed < Duration::from_millis(200), "{elapsed:?}");
}

async fn session(cwd: &str, runtime: Arc<IdeRuntime>) -> AgentSession {
    let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.to_owned()),
        agent_dir: Some(cwd.to_owned()),
        model_runtime: Some(model_runtime),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        ide_runtime: Some(runtime),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

#[tokio::test]
async fn sessions_see_connections_and_disconnections_on_the_shared_runtime() {
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                let dir = tempfile::tempdir().unwrap();
                let cwd = dir.path().to_str().unwrap();
                let fake = Arc::new(FakeIde::default());
                let runtime = Arc::new(IdeRuntime::with_connector(
                    dir.path(),
                    cwd,
                    Default::default(),
                    Arc::new(Connector(fake.clone())),
                ));
                fs::write(
                    dir.path().join("10001.lock"),
                    kiana_json::stringify(
                        &json!({"workspacePath": cwd, "pid": std::process::id()}),
                    ),
                )
                .unwrap();
                let first = session(cwd, runtime.clone()).await;
                let second = session(cwd, runtime.clone()).await;
                let cancel = CancellationToken::new();
                let runner = SystemGitRunner::default();
                let shared = second.ide_runtime().unwrap();
                assert!(!first.ide_runtime().unwrap().status().await.connected);
                assert!(
                    !shared
                        .send_turn_context_update(true, &cancel)
                        .await
                        .unwrap()
                );
                runtime.connect(&cancel).await.unwrap();
                let status =
                    execute_integration_command(&first, "/ide status", &runner, &cancel).await;
                assert!(matches!(
                    status,
                    IntegrationCommandOutcome::Output { text, exit_code: 0 }
                        if text.starts_with("Connected:")
                ));
                assert!(
                    shared
                        .send_turn_context_update(true, &cancel)
                        .await
                        .unwrap()
                );

                let output =
                    execute_integration_command(&first, "/ide disconnect", &runner, &cancel).await;
                assert_eq!(
                    output,
                    IntegrationCommandOutcome::Output {
                        text: "IDE disconnected".to_owned(),
                        exit_code: 0,
                    }
                );
                assert!(!shared.status().await.connected);
                assert!(
                    !shared
                        .send_turn_context_update(true, &cancel)
                        .await
                        .unwrap()
                );
                assert_eq!(fake.0.load(Ordering::Relaxed), 1);
            })
            .await
            .unwrap();
        })
        .await;
}
