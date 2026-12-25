use crate::session_support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_ai::api::fast_mode::{
    FAST_MODE_COOLDOWN_FLOOR_MS, FAST_MODE_FALLBACK_HOLD_MS, FAST_MODE_SHORT_RETRY_THRESHOLD_MS,
};
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxCore, FauxModelDefinition, FauxResponseStep,
    RegisterFauxProviderOptions, faux_assistant_message, faux_provider_with,
};
use kiana_ai::types::{AssistantMessage, Message, Model, StopReason};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session::fast_mode::{FastModeState, FastModeUnavailableReason};
use kiana_session::agent_session::{AgentSession, AgentSessionEvent, PromptOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};
use session_support::{TestEngine, empty_loader, install_engine, lock, run, subscribe_events};
use tokio::time::{Instant, advance};

const PRIMARY: &str = "faux-1";
const BACKUP: &str = "faux-2";
const ACCOUNT_ERROR: &str = "Fast mode is not enabled for this account";

struct Call {
    model: String,
    fast_mode: Option<Value>,
    at: Instant,
    messages: Vec<Message>,
}

struct Fixture {
    session: AgentSession,
    config: SessionConfig,
    faux: FauxCore,
    calls: Arc<Mutex<Vec<Call>>>,
    events: Arc<Mutex<Vec<AgentSessionEvent>>>,
    settings_path: PathBuf,
    initial_settings: Vec<u8>,
}

struct SessionConfig {
    cwd: String,
    agent_dir: String,
    model_runtime: ModelRuntime,
    primary: Model,
    _temp_dir: tempfile::TempDir,
    _engine: TestEngine,
}

impl SessionConfig {
    async fn create_session(&self) -> AgentSession {
        let manager = SessionManager::create(&self.cwd, Some(&self.agent_dir), None).unwrap();
        let settings_manager = SettingsManager::create(&self.cwd, &self.agent_dir);
        let loader = empty_loader(&self.cwd, &self.agent_dir, &settings_manager).await;
        create_agent_session(CreateAgentSessionOptions {
            cwd: Some(self.cwd.clone()),
            agent_dir: Some(self.agent_dir.clone()),
            session_manager: Some(manager),
            settings_manager: Some(settings_manager),
            resource_loader: Some(loader),
            model_runtime: Some(self.model_runtime.clone()),
            model: Some(self.primary.clone()),
            no_tools: Some(NoTools::All),
            ..Default::default()
        })
        .await
        .unwrap()
        .session
    }
}

impl Fixture {
    async fn new(opt_in: bool) -> Self {
        let engine = install_engine();
        let temp_dir = tempfile::tempdir().unwrap();
        let cwd = temp_dir.path().join("project");
        let agent_dir = temp_dir.path().join("agent");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&agent_dir).unwrap();
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(InMemoryCredentialStore::new())),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let provider = faux_provider_with(RegisterFauxProviderOptions {
            provider: Some("fast-mode-test".into()),
            models: Some(vec![
                FauxModelDefinition::new(PRIMARY),
                FauxModelDefinition::new(BACKUP),
            ]),
            ..Default::default()
        });
        let faux = provider.core().clone();
        model_runtime
            .register_native_provider(provider.provider)
            .unwrap();
        let mut primary = faux.get_model(Some(PRIMARY)).unwrap().clone();
        primary.name = "Fast Primary".into();
        primary.compat = Some(json!({"supportsFastMode": true}));
        let initial_settings = serde_json::to_vec_pretty(&json!({
            "fastMode": true,
            "fastModePerSessionOptIn": opt_in,
            "fallbackModels": [format!("{}/{BACKUP}", primary.provider)],
            "compaction": {"enabled": false},
            "memory": {"enabled": false},
            "retry": {"enabled": true, "maxRetries": 2, "baseDelayMs": 100}
        }))
        .unwrap();
        let settings_path = agent_dir.join("settings.json");
        std::fs::write(&settings_path, &initial_settings).unwrap();
        let config = SessionConfig {
            cwd: cwd.to_str().unwrap().into(),
            agent_dir: agent_dir.to_str().unwrap().into(),
            model_runtime,
            primary,
            _temp_dir: temp_dir,
            _engine: engine,
        };
        let session = config.create_session().await;
        let events = subscribe_events(&session);
        Self {
            session,
            config,
            faux,
            calls: Arc::default(),
            events,
            settings_path,
            initial_settings,
        }
    }

    fn respond(&self, responses: impl IntoIterator<Item = Option<&'static str>>) {
        self.faux.set_responses(
            responses
                .into_iter()
                .map(|error| {
                    let calls = Arc::clone(&self.calls);
                    FauxResponseStep::Factory(Arc::new(move |input| {
                        lock(&calls).push(Call {
                            model: input.model.id,
                            fast_mode: input.options.unwrap().extra.get("fastMode").cloned(),
                            at: Instant::now(),
                            messages: input.context.as_context().messages.clone(),
                        });
                        Box::pin(async move { Ok(response(error)) })
                    }))
                })
                .collect(),
        );
    }

    async fn prompt(&self) {
        self.session
            .prompt("Go".into(), PromptOptions::default())
            .await
            .unwrap();
    }

    fn requests(&self) -> Vec<(String, Option<Value>)> {
        lock(&self.calls)
            .iter()
            .map(|call| (call.model.clone(), call.fast_mode.clone()))
            .collect()
    }

    fn assert_requests(&self, expected: &[(&str, bool)]) {
        assert_eq!(
            self.requests(),
            expected
                .iter()
                .map(|(model, fast)| (model.to_string(), fast.then_some(Value::Bool(true))))
                .collect::<Vec<_>>()
        );
    }

    fn elapsed_between_attempts(&self) -> Duration {
        let calls = lock(&self.calls);
        calls[1].at - calls[0].at
    }

    fn assert_no_fallback_or_backoff(&self) {
        assert!(!lock(&self.events).iter().any(|event| matches!(
            event,
            AgentSessionEvent::FallbackModelSwitched { .. }
                | AgentSessionEvent::AutoRetryStart { .. }
        )));
    }

    fn assert_failure_omitted(&self) {
        assert!(lock(&self.calls)[1].messages.iter().all(|message| {
            !matches!(message, Message::Assistant(message) if message.stop_reason == StopReason::Error)
        }));
        assert_eq!(
            self.session
                .session_manager()
                .get_branch(None)
                .iter()
                .filter(|entry| matches!(entry, SessionEntry::ContextEdit(edit) if edit.replacement.is_none()))
                .count(),
            1
        );
    }

    fn assert_no_persistence(&self) {
        assert_eq!(
            std::fs::read(&self.settings_path).unwrap(),
            self.initial_settings
        );
        let models = self
            .session
            .session_manager()
            .get_branch(None)
            .into_iter()
            .filter_map(|entry| match entry {
                SessionEntry::ModelChange(change) => Some(change.model_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(models, [PRIMARY]);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.session.dispose();
    }
}

fn response(error: Option<&str>) -> AssistantMessage {
    faux_assistant_message(
        if error.is_some() {
            "partial failure"
        } else {
            "done"
        },
        FauxAssistantMessageOptions {
            stop_reason: error.map(|_| StopReason::Error),
            error_message: error.map(str::to_owned),
            ..Default::default()
        },
    )
}

async fn assert_cooldown(error: &'static str, remaining_ms: u64) {
    let f = Fixture::new(false).await;
    f.respond([Some(error), None]);
    f.prompt().await;
    f.assert_requests(&[(PRIMARY, true), (PRIMARY, false)]);
    assert_eq!(f.elapsed_between_attempts(), Duration::ZERO);
    assert_eq!(
        f.session.fast_mode_state(),
        FastModeState::Cooldown { remaining_ms }
    );
    f.assert_failure_omitted();
    f.assert_no_fallback_or_backoff();
    f.assert_no_persistence();
}

#[tokio::test(start_paused = true)]
async fn rate_limit_enters_cooldown_and_falls_back_to_standard() {
    run(async {
        assert_eq!(FAST_MODE_COOLDOWN_FLOOR_MS, 600_000);
        assert_cooldown("API error (429): retry-after: 601", 601_000).await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn cooldown_expires_and_fast_mode_resumes() {
    run(async {
        let f = Fixture::new(false).await;
        f.respond([Some("429 retry-after: 600"), None, None, None, None]);
        f.prompt().await;
        advance(Duration::from_secs(150)).await;
        f.prompt().await;
        advance(Duration::from_secs(449)).await;
        f.prompt().await;
        assert_eq!(
            f.session.fast_mode_state(),
            FastModeState::Cooldown { remaining_ms: 1000 }
        );
        advance(Duration::from_secs(1)).await;
        assert_eq!(f.session.fast_mode_state(), FastModeState::On);
        f.prompt().await;
        f.assert_requests(&[
            (PRIMARY, true),
            (PRIMARY, false),
            (PRIMARY, false),
            (PRIMARY, false),
            (PRIMARY, true),
        ]);
        f.assert_no_persistence();
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn missing_retry_after_uses_hold() {
    run(async {
        assert_eq!(FAST_MODE_FALLBACK_HOLD_MS, 1_800_000);
        let f = Fixture::new(false).await;
        f.respond([Some("HTTP 429: rate limited"), None]);
        f.prompt().await;
        assert_eq!(
            f.session.fast_mode_state(),
            FastModeState::Cooldown {
                remaining_ms: FAST_MODE_FALLBACK_HOLD_MS
            }
        );
        let fresh = f.config.create_session().await;
        assert_eq!(fresh.fast_mode_state(), FastModeState::On);
        fresh.dispose();
        f.assert_no_persistence();
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn fast_429_short_retry_after_retries_with_fast() {
    run(async {
        let f = Fixture::new(false).await;
        f.respond([Some("HTTP/1.1 429 retry_after: 5"), None]);
        f.prompt().await;
        f.assert_requests(&[(PRIMARY, true), (PRIMARY, true)]);
        assert_eq!(f.elapsed_between_attempts(), Duration::from_secs(5));
        assert_eq!(f.session.fast_mode_state(), FastModeState::On);
        f.assert_failure_omitted();
        f.assert_no_fallback_or_backoff();
        f.assert_no_persistence();
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn fast_429_long_retry_after_enters_cooldown() {
    run(async {
        assert_eq!(FAST_MODE_SHORT_RETRY_THRESHOLD_MS, 20_000);
        for error in ["HTTP 429: retry-after=25", "HTTP 429: retry-after=20"] {
            assert_cooldown(error, FAST_MODE_COOLDOWN_FLOOR_MS).await;
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn fast_429_without_retry_after_uses_hold() {
    run(assert_cooldown(
        "HTTP 429: rate limited",
        FAST_MODE_FALLBACK_HOLD_MS,
    ))
    .await;
}

#[tokio::test(start_paused = true)]
async fn fast_mode_not_enabled_disables_for_session() {
    run(async {
        const ERROR: &str = "400 Fast mode is not enabled";
        let f = Fixture::new(false).await;
        f.respond([Some(ERROR), None, Some(ERROR)]);
        f.prompt().await;
        assert_eq!(f.elapsed_between_attempts(), Duration::ZERO);
        assert_eq!(f.session.fast_mode_state(), FastModeState::Off);
        assert_eq!(
            f.session.fast_mode_unavailable_reason(),
            Some(FastModeUnavailableReason::NotEnabledForAccount)
        );
        assert_eq!(
            f.session.set_fast_mode_enabled(true),
            Err(ACCOUNT_ERROR.into())
        );
        f.assert_failure_omitted();
        f.prompt().await;
        f.assert_requests(&[(PRIMARY, true), (PRIMARY, false), (PRIMARY, false)]);
        assert_eq!(
            lock(&f.events)
                .iter()
                .filter(|event| matches!(
                    event,
                    AgentSessionEvent::HookNotification { message, level, .. }
                        if message == ACCOUNT_ERROR && level == "warning"
                ))
                .count(),
            1
        );
        let fresh = f.config.create_session().await;
        assert_eq!(fresh.fast_mode_state(), FastModeState::On);
        fresh.dispose();
        f.assert_no_fallback_or_backoff();
        f.assert_no_persistence();
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn overload_uses_fallback_not_cooldown() {
    run(async {
        let f = Fixture::new(false).await;
        let statuses = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&statuses);
        let session = f.session.clone();
        let unsubscribe = f.session.subscribe(Arc::new(move |event| {
            if matches!(
                event,
                AgentSessionEvent::AutoRetryStart { .. }
                    | AgentSessionEvent::FallbackModelSwitched { .. }
            ) {
                lock(&captured).push(session.format_fast_mode_status());
            }
        }));
        let overload = Some("HTTP 529: overloaded, retry-after: 600");
        f.respond([overload, overload, overload, None, None]);
        f.prompt().await;
        unsubscribe();
        assert_eq!(
            &*lock(&statuses),
            &[
                "Fast mode: on (Fast Primary)",
                "Fast mode: on (Fast Primary)",
                "Fast mode: off (unsupported model)"
            ]
        );
        f.assert_requests(&[
            (PRIMARY, true),
            (PRIMARY, true),
            (PRIMARY, true),
            (BACKUP, false),
        ]);
        let backup = f.faux.get_model(Some(BACKUP)).unwrap();
        let expected = format!("Fast mode disabled: {} does not support it", backup.name);
        assert_eq!(
            lock(&f.events)
                .iter()
                .filter(|event| matches!(
                    event,
                    AgentSessionEvent::HookNotification { message, level, .. }
                        if message == &expected && level == "warning"
                ))
                .count(),
            1
        );
        assert_eq!(f.session.fast_mode_state(), FastModeState::On);
        f.prompt().await;
        assert_eq!(
            f.requests().last(),
            Some(&(PRIMARY.into(), Some(Value::Bool(true))))
        );
        f.assert_no_persistence();
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn fast_retry_wait_is_cancellable() {
    run(async {
        let f = Fixture::new(false).await;
        f.respond([Some("429 retry-after: 5"), None]);
        let cancel = async {
            while !f.session.is_retrying() {
                tokio::task::yield_now().await;
            }
            f.session.request_abort();
        };
        let prompt = f.prompt();
        tokio::pin!(prompt);
        tokio::select! {
            () = &mut prompt => panic!("prompt settled before entering the fast retry wait"),
            () = cancel => {}
        }
        prompt.await;
        f.assert_requests(&[(PRIMARY, true)]);
        assert_eq!(f.session.fast_mode_state(), FastModeState::On);
        assert!(
            lock(&f.events)
                .iter()
                .any(|event| matches!(event, AgentSessionEvent::AgentSettled { aborted: true }))
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn per_session_opt_in_keeps_standard_429_out_of_fast_cooldown() {
    run(async {
        let f = Fixture::new(true).await;
        assert_eq!(f.session.fast_mode_state(), FastModeState::Off);
        f.respond([Some("HTTP 429 retry-after=25"), None]);
        f.prompt().await;
        f.assert_requests(&[(PRIMARY, false), (PRIMARY, false)]);
        assert_eq!(f.elapsed_between_attempts(), Duration::from_millis(100));
        assert_eq!(f.session.set_fast_mode_enabled(true), Ok(FastModeState::On));
        f.respond([None]);
        f.prompt().await;
        f.assert_requests(&[(PRIMARY, false), (PRIMARY, false), (PRIMARY, true)]);
        f.assert_no_persistence();
    })
    .await;
}
