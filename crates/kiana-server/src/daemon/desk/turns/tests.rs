//! Tests that a desk model switch reserves the conversation until it finishes.

use super::*;
use http_body_util::BodyExt;
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::auth::types::{
    ApiKeyAuth, ApiKeyAuthInput, AuthCheck, AuthError, AuthResult, AuthType, ModelAuth,
    ProviderAuth,
};
use kiana_ai::models::provider::{CreateProviderOptions, ProviderApiImpl, create_provider};
use kiana_ai::providers::faux::{
    FauxModelDefinition, RegisterFauxProviderOptions, create_faux_core,
};
use kiana_ai::types::AnyModel;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::personal_home::prepare_desk;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session::workspace_home::{self, WorkspaceHome};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

const WAIT: Duration = Duration::from_secs(10);

fn ready_check() -> Result<Option<AuthCheck>, AuthError> {
    Ok(Some(AuthCheck {
        source: Some("test".to_string()),
        r#type: AuthType::ApiKey,
    }))
}

/// Holds model authentication open so a test can observe the in-flight switch.
struct GateAuth {
    enabled: Arc<AtomicBool>,
    fail: Arc<AtomicBool>,
    entered: mpsc::UnboundedSender<()>,
    release: watch::Sender<bool>,
}

#[async_trait::async_trait]
impl ApiKeyAuth for GateAuth {
    fn name(&self) -> &str {
        "Gate"
    }

    fn has_check(&self) -> bool {
        true
    }

    async fn check(&self, _input: ApiKeyAuthInput<'_>) -> Result<Option<AuthCheck>, AuthError> {
        if !self.enabled.load(Ordering::SeqCst) {
            return ready_check();
        }
        let _ = self.entered.send(());
        let mut release = self.release.subscribe();
        loop {
            if *release.borrow() {
                break;
            }
            if release.changed().await.is_err() {
                break;
            }
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err(AuthError::new("gate auth failure"));
        }
        ready_check()
    }

    async fn resolve(&self, _input: ApiKeyAuthInput<'_>) -> Result<Option<AuthResult>, AuthError> {
        Ok(Some(AuthResult::new(ModelAuth {
            api_key: Some("faux-key".to_string()),
            headers: None,
            base_url: None,
        })))
    }
}

struct Fixture {
    desk: Rc<Desk>,
    client: DeskClient,
    session: AgentSession,
    models: Vec<Model>,
    enabled: Arc<AtomicBool>,
    fail: Arc<AtomicBool>,
    release: watch::Sender<bool>,
    entered: mpsc::UnboundedReceiver<()>,
    _home: WorkspaceHome,
    _temp: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let base = workspace_home::root(temp.path(), None);
    let desk_path = prepare_desk(&base).unwrap();
    let home = WorkspaceHome::prepare(&base, &desk_path).unwrap();
    let desk_cwd = desk_path.to_str().unwrap().to_owned();
    let manager = home.open(&desk_cwd).unwrap();
    let faux = create_faux_core(RegisterFauxProviderOptions {
        provider: Some("gate".to_string()),
        models: Some(vec![
            FauxModelDefinition::new("one"),
            FauxModelDefinition::new("two"),
        ]),
        ..Default::default()
    });
    let provider_id = faux.provider().to_owned();
    let models = faux.models().to_vec();
    let enabled = Arc::new(AtomicBool::new(false));
    let fail = Arc::new(AtomicBool::new(false));
    let (release, _) = watch::channel(false);
    let (entered, entered_rx) = mpsc::unbounded_channel();
    let gate: Arc<dyn ApiKeyAuth> = Arc::new(GateAuth {
        enabled: Arc::clone(&enabled),
        fail: Arc::clone(&fail),
        entered,
        release: release.clone(),
    });
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        refresh_on_create: Some(false),
        ..CreateModelRuntimeOptions::with_credentials(Arc::new(InMemoryCredentialStore::new()))
    })
    .await
    .unwrap();
    let provider = create_provider(CreateProviderOptions {
        id: provider_id.clone(),
        name: Some(provider_id),
        base_url: Some(models[0].base_url.clone()),
        auth: ProviderAuth {
            api_key: Some(gate),
            oauth: None,
        },
        models: models.iter().cloned().map(AnyModel::Chat).collect(),
        api: Some(ProviderApiImpl::Single(Arc::new(faux))),
        ..Default::default()
    })
    .unwrap();
    let _ = runtime
        .register_extensions(|batch| {
            batch.register_native_provider(provider).unwrap();
        })
        .await
        .unwrap();
    let continuity = ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        work: false,
        acceptance: false,
        ..ContinuityOptions::new(temp.path())
    };
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(desk_cwd),
        agent_dir: Some(base.to_string_lossy().into_owned()),
        model_runtime: Some(runtime),
        model: Some(models[0].clone()),
        session_manager: Some(manager),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        continuity: Some(continuity),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    session.work_engine().open_pm_home().unwrap();
    assert!(session.on_pm_home());
    let client = DeskClient::new(session.clone()).unwrap();
    let desk = Rc::new(Desk {
        endpoint: Endpoint::Tcp("127.0.0.1:0".parse().unwrap()),
        token: "test-token".to_string(),
        admission: Admission::default(),
        session: session.clone(),
        office: client.office(),
        grants: RefCell::default(),
        editor: None,
        device_handoffs: false,
        inbox: RefCell::default(),
        conversation: client.conversation.clone(),
        image_cache: RefCell::default(),
        pending: RefCell::new(None),
        executor: None,
        batch: RefCell::default(),
        dispatch_review: RefCell::default(),
        review_tools: false,
        question_read: Semaphore::new(1),
        channel_read: Semaphore::new(1),
        shutdown: CancellationToken::new(),
    });
    Fixture {
        desk,
        client,
        session,
        models,
        enabled,
        fail,
        release,
        entered: entered_rx,
        _home: home,
        _temp: temp,
    }
}

fn model_body(revision: u64, model: &Model) -> String {
    json!({
        "revision": revision,
        "provider": &model.provider,
        "id": &model.id,
    })
    .to_string()
}

async fn wait_entered(entered: &mut mpsc::UnboundedReceiver<()>) {
    tokio::time::timeout(WAIT, entered.recv())
        .await
        .expect("model switch never reached authentication")
        .expect("authentication gate closed");
}

#[tokio::test(flavor = "current_thread")]
async fn model_switch_reserves_conversation_until_auth_finishes() {
    tokio::task::LocalSet::new()
        .run_until(tokio::time::timeout(WAIT, async {
            let mut fixture = fixture().await;
            let desk = Rc::clone(&fixture.desk);
            let client = fixture.client.clone();
            let session = fixture.session.clone();
            let first = fixture.models[0].clone();
            let second = fixture.models[1].clone();

            // While authentication is pending, turns, terminal input and other
            // switches are rejected and the snapshot advertises the switch.
            {
                fixture.enabled.store(true, Ordering::SeqCst);
                fixture.fail.store(false, Ordering::SeqCst);
                fixture.release.send_replace(false);
                let revision = client.revision();
                let body = model_body(revision, &second);
                let mut switching = Box::pin(desk.select_model(body.as_bytes()));
                tokio::select! {
                    _ = &mut switching => panic!("model switch finished before authentication"),
                    _ = wait_entered(&mut fixture.entered) => {}
                }
                assert!(desk.conversation.borrow().model_switching);
                assert!(!desk.conversation.borrow().idle_at(revision));
                assert!(client.busy());
                assert!(client.begin_terminal("hello").is_err());
                let turn = json!({"revision": revision, "text": "hello"}).to_string();
                assert_eq!(
                    desk.submit(false, turn.as_bytes()).status(),
                    StatusCode::CONFLICT
                );
                let again = model_body(revision, &first);
                assert_eq!(
                    desk.select_model(again.as_bytes()).await.status(),
                    StatusCode::CONFLICT
                );
                let snapshot = desk
                    .snapshot()
                    .await
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes();
                let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
                assert_eq!(snapshot["modelSwitching"], json!(true));
                assert_eq!(snapshot["revision"], json!(revision));
                fixture.release.send_replace(true);
                let response = tokio::time::timeout(WAIT, &mut switching)
                    .await
                    .expect("model switch did not finish");
                assert_eq!(response.status(), StatusCode::OK);
                let reply_body = response.into_body().collect().await.unwrap().to_bytes();
                let reply: Value = serde_json::from_slice(&reply_body).unwrap();
                assert_eq!(reply["revision"], json!(revision + 1));
                assert_eq!(reply["model"], json!(second.id.as_str()));
                assert_eq!(reply["previous"]["id"], json!(first.id.as_str()));
                assert_eq!(session.model().unwrap().id, second.id);
                assert!(!desk.conversation.borrow().model_switching);
                assert_eq!(client.revision(), revision + 1);
                assert!(!client.busy());
            }

            // A failed authentication releases the reservation without bumping the revision.
            {
                fixture.enabled.store(true, Ordering::SeqCst);
                fixture.fail.store(true, Ordering::SeqCst);
                fixture.release.send_replace(false);
                let revision = client.revision();
                let body = model_body(revision, &first);
                let mut switching = Box::pin(desk.select_model(body.as_bytes()));
                tokio::select! {
                    _ = &mut switching => panic!("model switch finished before authentication"),
                    _ = wait_entered(&mut fixture.entered) => {}
                }
                assert!(desk.conversation.borrow().model_switching);
                fixture.release.send_replace(true);
                let response = tokio::time::timeout(WAIT, &mut switching)
                    .await
                    .expect("model switch did not finish");
                assert_eq!(response.status(), StatusCode::CONFLICT);
                assert_eq!(session.model().unwrap().id, second.id);
                assert_eq!(client.revision(), revision);
                assert!(!desk.conversation.borrow().model_switching);
                assert!(desk.conversation.borrow().idle_at(revision));
                assert!(!client.busy());
                fixture.fail.store(false, Ordering::SeqCst);
            }

            // Cancelling an in-flight switch also releases the reservation.
            {
                fixture.enabled.store(true, Ordering::SeqCst);
                fixture.fail.store(false, Ordering::SeqCst);
                fixture.release.send_replace(false);
                let revision = client.revision();
                {
                    let body = model_body(revision, &first);
                    let mut switching = Box::pin(desk.select_model(body.as_bytes()));
                    tokio::select! {
                        _ = &mut switching => panic!("model switch finished before authentication"),
                        _ = wait_entered(&mut fixture.entered) => {}
                    }
                    assert!(desk.conversation.borrow().model_switching);
                }
                assert!(!desk.conversation.borrow().model_switching);
                assert!(desk.conversation.borrow().idle_at(revision));
                assert!(!client.busy());
                assert!(client.begin_terminal("hello").is_ok());
                fixture.release.send_replace(true);
            }
            session.dispose();
        }))
        .await
        .expect("desk model switch test timed out");
}
