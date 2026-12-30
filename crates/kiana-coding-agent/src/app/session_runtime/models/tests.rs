use super::*;
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_config::models::runtime::CreateModelRuntimeOptions;
use kiana_config::settings::Settings;
use std::sync::Arc;

struct EmptyAuthContext;

#[async_trait::async_trait]
impl kiana_ai::auth::types::AuthContext for EmptyAuthContext {
    async fn env(&self, _name: &str) -> Option<String> {
        None
    }
    async fn file_exists(&self, _path: &str) -> bool {
        false
    }
}

async fn offline_runtime() -> ModelRuntime {
    ModelRuntime::create(CreateModelRuntimeOptions {
        auth_context: Some(Arc::new(EmptyAuthContext)),
        refresh_on_create: Some(false),
        ..CreateModelRuntimeOptions::with_credentials(Arc::new(InMemoryCredentialStore::new()))
    })
    .await
    .expect("create offline model runtime")
}

#[tokio::test]
async fn startup_default_respects_effective_thinking_settings() {
    use ModelThinkingLevel::{High, Low, Medium, Off};
    let runtime = offline_runtime().await;
    runtime
        .set_runtime_api_key("openai", "fixture", Default::default())
        .await
        .expect("configure the built-in provider in memory");
    let start = |cli, per_model: Option<ModelThinkingLevel>, global, budget: Option<f64>| {
        let settings = SettingsManager::in_memory(Settings {
            default_provider: Some("openai".into()),
            default_model: Some("gpt-6-luna".into()),
            always_thinking_enabled: Some(false),
            default_thinking_level: global,
            model_thinking_levels: per_model
                .map(|level| [("openai/gpt-6-luna".into(), level)].into()),
            thinking_budgets: budget.map(|medium| {
                kiana_config::settings::ThinkingBudgetsSettings {
                    medium: Some(medium),
                    ..Default::default()
                }
            }),
            ..Default::default()
        });
        let parsed = Args {
            thinking: cli,
            ..Default::default()
        };
        let mut built =
            build_session_options(&parsed, &[], false, false, None, &runtime, &settings);
        apply_startup_model_guard(
            &parsed,
            &runtime,
            &settings,
            false,
            AppMode::Print,
            &mut built,
        );
        assert_eq!(
            built.model.as_ref().map(|model| model.id.as_str()),
            Some("gpt-6-luna")
        );
        built.thinking_level
    };
    assert_eq!(start(None, None, None, None), Some(Off));
    assert_eq!(start(None, None, None, Some(256.0)), Some(Medium));
    assert_eq!(start(None, None, Some(Low), None), Some(Low));
    assert_eq!(start(None, Some(High), Some(Low), None), Some(High));
    assert_eq!(start(Some(Off), Some(High), Some(Low), None), Some(Off));
}

#[test]
fn thinking_entry_alone_restores_session_instead_of_applying_defaults() {
    let mut manager =
        super::super::SessionManager::in_memory(env!("CARGO_MANIFEST_DIR"), None, None)
            .expect("create in-memory session");
    assert!(!has_session_history(&manager));
    manager
        .append_thinking_level_change("off")
        .expect("record effort before the first prompt");
    assert!(manager.build_session_context().messages.is_empty());
    assert!(has_session_history(&manager));
}

#[tokio::test]
async fn unconfigured_saved_provider_requires_a_choice_and_only_echoes_builtin_ids() {
    let runtime = offline_runtime().await;
    for (provider, id, known) in [
        ("openai", "gpt-6-luna", true),
        ("https://private.invalid", "private\x1b[31m", false),
    ] {
        let settings = SettingsManager::in_memory(Settings {
            default_provider: Some(provider.into()),
            default_model: Some(id.into()),
            ..Default::default()
        });
        let parsed = Args::default();
        for (mode, kind) in [
            (AppMode::Print, DiagnosticKind::Error),
            (AppMode::Interactive, DiagnosticKind::Warning),
        ] {
            let mut built =
                build_session_options(&parsed, &[], false, false, None, &runtime, &settings);
            apply_startup_model_guard(&parsed, &runtime, &settings, false, mode, &mut built);
            assert!(built.model.is_none());
            assert_eq!(built.defer_model_selection, mode == AppMode::Interactive);
            let [notice] = built.diagnostics.as_slice() else {
                panic!("expected a single model diagnostic")
            };
            assert_eq!(notice.kind, kind);
            assert!(notice.message.contains("渠道尚未配置"));
            assert!(notice.message.contains("/model"));
            assert_eq!(notice.message.contains("openai/gpt-6-luna"), known);
            assert!(!notice.message.contains("private"));
            assert!(!notice.message.chars().any(char::is_control));
        }
    }
}

#[tokio::test]
async fn saved_provider_does_not_block_listing_or_session_restore() {
    let runtime = offline_runtime().await;
    let settings = SettingsManager::in_memory(Settings {
        default_provider: Some("openai".into()),
        default_model: Some("gpt-6-luna".into()),
        ..Default::default()
    });
    for existing in [true, false] {
        let parsed = Args {
            list_models: (!existing).then_some(crate::cli::args::ListModelsArg::True),
            ..Default::default()
        };
        let mut built =
            build_session_options(&parsed, &[], existing, false, None, &runtime, &settings);
        apply_startup_model_guard(
            &parsed,
            &runtime,
            &settings,
            existing,
            AppMode::Print,
            &mut built,
        );
        assert!(built.diagnostics.is_empty());
        assert!(!built.defer_model_selection);
    }
}
