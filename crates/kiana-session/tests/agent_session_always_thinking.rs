use crate::session_support;

use std::sync::{Arc, Mutex};

use kiana_agent_core::types::AgentMessage;
use kiana_ai::event_stream::create_assistant_message_event_stream;
use kiana_ai::providers::faux::faux_assistant_message;
use kiana_ai::types::{
    Message, Model, ModelInputModality, ModelThinkingLevel, ThinkingBudgets, ThinkingLevel,
    UserContent, UserMessage, UserRole,
};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::logging::{LogLevel, init_with_level};
use kiana_config::models::composer::{
    ProviderChatModelConfig, ProviderConfigInput, ProviderModelConfig, ProviderModelConfigBase,
};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session::{AgentSession, PromptOptions};
use kiana_session::sdk::{
    CreateAgentSessionOptions, CreateAgentSessionResult, create_agent_session,
};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};

use ModelThinkingLevel::{High, Low, Medium, Minimal, Off};
use session_support::{TestEngine, empty_loader, install_engine, lock, run, settings};

const PROVIDER: &str = "verbosity-capture";
const FIRST_MODEL: &str = "reasoning-a";
const SECOND_MODEL: &str = "reasoning-b";

struct Fixture {
    _engine: TestEngine,
    temp_dir: tempfile::TempDir,
    cwd: String,
    agent_dir: String,
    model_runtime: ModelRuntime,
    settings_manager: SettingsManager,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
}

async fn open_session(
    fixture: &Fixture,
    manager: SessionManager,
    model: Option<Model>,
    thinking_level: Option<ModelThinkingLevel>,
) -> CreateAgentSessionResult {
    let loader = empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await;
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        model,
        thinking_level,
        model_runtime: Some(fixture.model_runtime.clone()),
        settings_manager: Some(fixture.settings_manager.clone()),
        session_manager: Some(manager),
        resource_loader: Some(loader),
        ..Default::default()
    })
    .await
    .expect("create session")
}

fn memory_session(fixture: &Fixture) -> SessionManager {
    SessionManager::in_memory(&fixture.cwd, None, None).expect("in-memory session")
}

fn reasoning_model(fixture: &Fixture, id: &str) -> Model {
    fixture
        .model_runtime
        .get_model(PROVIDER, id)
        .expect("reasoning model")
}

fn append_user_message(manager: &mut SessionManager) {
    manager
        .append_message(AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            timestamp: 0,
            content: UserContent::Text("hello".into()),
        })))
        .expect("append user message");
}

fn saved_thinking_levels(session: &AgentSession) -> Vec<String> {
    session
        .session_manager()
        .get_entries()
        .into_iter()
        .filter_map(|entry| match entry {
            SessionEntry::ThinkingLevelChange(entry) => Some(entry.thinking_level),
            _ => None,
        })
        .collect()
}

struct CapturedRequest {
    verbosity: Option<Value>,
    reasoning: Option<ThinkingLevel>,
}

async fn fixture(settings_json: Value) -> Fixture {
    let temp_dir = tempfile::tempdir().expect("fixture directory");
    let cwd = temp_dir.path().join("project");
    let agent_dir = temp_dir.path().join("agent");
    std::fs::create_dir_all(&cwd).expect("project directory");
    std::fs::create_dir_all(&agent_dir).expect("agent directory");
    let engine = install_engine();
    let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .expect("model runtime");
    let models = [FIRST_MODEL, SECOND_MODEL]
        .into_iter()
        .map(|id| {
            ProviderModelConfig::Chat(ProviderChatModelConfig {
                base: ProviderModelConfigBase {
                    id: id.into(),
                    name: id.into(),
                    input: vec![ModelInputModality::Text],
                    ..Default::default()
                },
                reasoning: true,
                context_window: 128_000.0,
                max_tokens: 4096.0,
                ..Default::default()
            })
        })
        .collect();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    model_runtime
        .register_provider(
            PROVIDER,
            ProviderConfigInput {
                base_url: Some("https://capture.invalid/v1".into()),
                api: Some("openai-responses".into()),
                api_key: Some("capture-key".into()),
                models: Some(models),
                stream_simple: Some(Arc::new(move |model, _, options| {
                    lock(&captured).push(CapturedRequest {
                        verbosity: options.base.extra.get("textVerbosity").cloned(),
                        reasoning: options.reasoning,
                    });
                    let mut message = faux_assistant_message("ok", Default::default());
                    message.api.clone_from(&model.api);
                    message.provider.clone_from(&model.provider);
                    message.model.clone_from(&model.id);
                    let stream = create_assistant_message_event_stream();
                    stream.end(message);
                    stream
                })),
                ..Default::default()
            },
        )
        .expect("register capture provider");
    Fixture {
        _engine: engine,
        temp_dir,
        cwd: cwd.to_string_lossy().into_owned(),
        agent_dir: agent_dir.to_string_lossy().into_owned(),
        model_runtime,
        settings_manager: SettingsManager::in_memory(settings(settings_json)),
        requests,
    }
}

#[tokio::test]
async fn default_thinking_level_is_medium() {
    run(async {
        let fixture = fixture(json!({})).await;
        let mut model = reasoning_model(&fixture, FIRST_MODEL);
        model.thinking_level_map = Some(
            [
                (ModelThinkingLevel::Xhigh, Some("xhigh".into())),
                (ModelThinkingLevel::Max, Some("max".into())),
            ]
            .into_iter()
            .collect(),
        );
        let path = fixture.temp_dir.path().join("new-session.jsonl");
        let manager = SessionManager::open(path.to_str().unwrap(), None, Some(&fixture.cwd))
            .expect("new session manager");
        let created = open_session(&fixture, manager, Some(model), None).await;
        assert_eq!(created.session.thinking_level(), Medium);
        assert!(created.model_fallback_message.is_none());
        created.session.with_session_manager_mut(append_user_message);
        let contents = std::fs::read_to_string(path).expect("new session file");
        let mut lines = contents.lines().skip(1);
        let model_change: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(model_change["type"], "model_change");
        let line = lines.next().expect("thinking metadata");
        let thinking: Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            line,
            format!(
                r#"{{"type":"thinking_level_change","id":{},"parentId":{},"timestamp":{},"thinkingLevel":"medium"}}"#,
                thinking["id"], model_change["id"], thinking["timestamp"],
            ),
        );
        created.session.dispose();
    })
    .await;
}

#[tokio::test]
async fn always_thinking_disabled_defaults_to_off() {
    run(async {
        let fixture = fixture(json!({ "alwaysThinkingEnabled": false })).await;
        let model = reasoning_model(&fixture, FIRST_MODEL);
        let created = open_session(
            &fixture,
            memory_session(&fixture),
            Some(model.clone()),
            None,
        )
        .await;
        assert_eq!(created.session.thinking_level(), Off);
        assert!(created.model_fallback_message.is_none());
        created
            .session
            .prompt("hello".into(), PromptOptions::default())
            .await
            .unwrap();
        {
            let requests = lock(&fixture.requests);
            let request = requests.first().expect("provider request");
            assert!(request.reasoning.is_none());
            assert!(request.verbosity.is_none());
        }
        created.session.dispose();

        fixture.settings_manager.set_default_thinking_level(High);
        let explicit =
            open_session(&fixture, memory_session(&fixture), Some(model), Some(Off)).await;
        assert_eq!(explicit.session.thinking_level(), Off);
        assert!(explicit.model_fallback_message.is_none());
        explicit.session.dispose();
    })
    .await;
}

#[tokio::test]
async fn clamp_up_for_models_without_off() {
    run(async {
        let fixture = fixture(json!({ "alwaysThinkingEnabled": false })).await;
        let mut model = reasoning_model(&fixture, FIRST_MODEL);
        model.thinking_level_map = Some([(Off, None)].into_iter().collect());
        let created = open_session(
            &fixture,
            memory_session(&fixture),
            Some(model.clone()),
            None,
        )
        .await;
        assert_eq!(created.session.thinking_level(), Minimal);
        let warning = created.model_fallback_message.expect("clamp warning");
        assert!(warning.contains("alwaysThinkingEnabled=false cannot turn thinking off"));
        assert!(warning.contains(&format!("{}/{}", model.provider, model.id)));

        for _ in 0..2 {
            created
                .session
                .set_model(model.clone(), Default::default())
                .await
                .unwrap();
        }
        assert_eq!(created.session.thinking_level(), Minimal);
        assert_eq!(
            created
                .session
                .settings_config_diagnostics()
                .iter()
                .filter(|entry| *entry == &warning)
                .count(),
            1,
        );
        created.session.dispose();
    })
    .await;
}

#[tokio::test]
async fn explicit_budget_wins_over_always_thinking_false() {
    run(async {
        let fixture = fixture(json!({
            "alwaysThinkingEnabled": false,
            "thinkingBudgets": { "medium": 4096, "xhigh": 24_000.75, "max": 0 },
        }))
        .await;
        let log = init_with_level(&fixture.agent_dir, LogLevel::Debug);
        assert!(log.enabled);
        let created = open_session(
            &fixture,
            memory_session(&fixture),
            Some(reasoning_model(&fixture, FIRST_MODEL)),
            None,
        )
        .await;
        assert_eq!(created.session.thinking_level(), Medium);
        assert!(created.model_fallback_message.is_none());
        assert_eq!(
            created.session.agent().thinking_budgets(),
            Some(ThinkingBudgets {
                medium: Some(4_096),
                xhigh: Some(24_000),
                max: Some(0),
                ..ThinkingBudgets::default()
            })
        );
        created.session.dispose();
        init_with_level(&fixture.agent_dir, LogLevel::Off);
        let contents = std::fs::read_to_string(log.path).unwrap();
        assert!(contents.contains(
            "Explicit thinking budget takes precedence over alwaysThinkingEnabled=false"
        ));
    })
    .await;
}

#[tokio::test]
async fn all_default_paths_honor_always_thinking_setting() {
    run(async {
        let fixture = fixture(json!({ "alwaysThinkingEnabled": false })).await;
        let first = reasoning_model(&fixture, FIRST_MODEL);
        fixture
            .settings_manager
            .set_default_model_and_provider(first.provider.clone(), first.id.clone());
        let new = open_session(&fixture, memory_session(&fixture), None, None).await;
        assert_eq!(new.session.model().unwrap().id, first.id);
        assert_eq!(new.session.thinking_level(), Off, "initial model discovery");
        new.session.dispose();

        let path = fixture
            .temp_dir
            .path()
            .join("session-without-thinking.jsonl");
        let path = path.to_str().unwrap();
        let mut manager = SessionManager::open(path, None, Some(&fixture.cwd)).unwrap();
        manager
            .append_model_change(&first.provider, &first.id)
            .unwrap();
        append_user_message(&mut manager);
        let manager = SessionManager::open(path, None, Some(&fixture.cwd)).unwrap();
        let resumed = open_session(&fixture, manager, None, None).await.session;
        let before_open = std::fs::read(path).unwrap();
        assert_eq!(resumed.thinking_level(), Off, "resume without saved effort");
        assert!(
            saved_thinking_levels(&resumed).is_empty(),
            "cold open must not backfill thinking level to disk"
        );
        assert_eq!(std::fs::read(path).unwrap(), before_open);

        resumed.set_thinking_level(High, Default::default());
        let second = reasoning_model(&fixture, SECOND_MODEL);
        resumed
            .set_model(second.clone(), Default::default())
            .await
            .unwrap();
        assert_eq!(
            resumed.thinking_level(),
            Off,
            "switch from a session-selected effort"
        );

        fixture
            .settings_manager
            .set_cli_overrides(json!({ "alwaysThinkingEnabled": true }));
        assert_eq!(
            resumed.thinking_level(),
            Off,
            "active effort survives settings changes"
        );
        resumed
            .set_model(first.clone(), Default::default())
            .await
            .unwrap();
        assert_eq!(
            resumed.thinking_level(),
            Medium,
            "switch reads updated settings"
        );

        let second_key = format!("{}/{}", second.provider, second.id);
        fixture.settings_manager.set_cli_overrides(json!({
            "alwaysThinkingEnabled": false,
            "defaultThinkingLevel": "high",
            "modelThinkingLevels": { second_key: "low" },
        }));
        resumed.set_model(second, Default::default()).await.unwrap();
        assert_eq!(
            resumed.thinking_level(),
            Low,
            "per-model override precedes global default"
        );
        resumed.set_model(first, Default::default()).await.unwrap();
        assert_eq!(
            resumed.thinking_level(),
            High,
            "global default precedes always-thinking"
        );
        resumed.dispose();
    })
    .await;
}

#[tokio::test]
async fn resumes_legacy_session_without_rewriting_thinking_level() {
    run(async {
        let fixture = fixture(json!({ "alwaysThinkingEnabled": false })).await;
        let model = reasoning_model(&fixture, FIRST_MODEL);
        let path = fixture.temp_dir.path().join("legacy-session.jsonl");
        let legacy = concat!(
            r#"{"type":"session","version":3,"id":"73381ddb-b2d8-4fa7-96e6-65e4a26b9388","timestamp":"2024-01-01T00:00:00.000Z","cwd":"/legacy"}"#, "\n",
            r#"{"type":"thinking_level_change","id":"12345678","parentId":null,"timestamp":"2024-01-01T00:00:00.000Z","thinkingLevel":"medium"}"#, "\n",
            r#"{"type":"message","id":"87654321","parentId":"12345678","timestamp":"2024-01-01T00:00:00.000Z","message":{"role":"user","content":"old message","timestamp":0}}"#, "\n",
        );
        std::fs::write(&path, legacy).expect("write legacy fixture");
        let migrated = legacy.replacen("\"version\":3", "\"version\":4", 1);
        for (explicit, expected) in [(None, Medium), (Some(High), High)] {
            let manager = SessionManager::open(path.to_str().unwrap(), None, Some(&fixture.cwd))
                .expect("open legacy session");
            let resumed = open_session(&fixture, manager, Some(model.clone()), explicit)
                .await
                .session;
            assert_eq!(resumed.thinking_level(), expected);
            assert_eq!(saved_thinking_levels(&resumed), ["medium"]);
            resumed.dispose();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), migrated);
        }

        let backups: Vec<_> = std::fs::read_dir(fixture.temp_dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("legacy-session.jsonl.bak-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), legacy);

        let new = open_session(&fixture, memory_session(&fixture), Some(model), None).await.session;
        assert_eq!(new.thinking_level(), Off);
        new.dispose();
    })
    .await;
}

#[tokio::test]
async fn text_verbosity_setting_flows_into_request_options() {
    run(async {
        let fixture = fixture(json!({ "textVerbosity": "high" })).await;
        let model = reasoning_model(&fixture, FIRST_MODEL);
        let session = open_session(&fixture, memory_session(&fixture), Some(model), None)
            .await
            .session;
        session
            .prompt("first".into(), PromptOptions::default())
            .await
            .unwrap();
        fixture
            .settings_manager
            .set_cli_overrides(json!({ "textVerbosity": "low" }));
        session
            .prompt("second".into(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(
            lock(&fixture.requests)
                .iter()
                .map(|request| request.verbosity.clone())
                .collect::<Vec<_>>(),
            [Some(json!("high")), Some(json!("low"))],
        );
        session.dispose();
    })
    .await;
}
