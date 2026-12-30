//! Discover the chosen account before matching a model or a scope. A temporary
//! key may be used on one unambiguous provider only.
use super::super::runtime_models::{
    BuiltSessionOptions, build_session_options, discover_startup_models, named_provider,
    resolve_runtime_model_scope,
};
use super::super::support::js_truthy;
use super::CreateRuntimeCaptures;
use crate::cli::args::Args;
use crate::ephemeral::{SecretString, clear_credential};
use kiana_ai::auth::types::{ApiKeyCredential, AuthOperationOptions, Credential, CredentialStore};
use kiana_ai::models::ModelsRefreshOptions;
use kiana_ai::types::ModelThinkingLevel;
use kiana_config::models::model_family::{
    UNMAPPED_THINKING_NOTICE, apply_family_thinking, family_thinking_template,
    missing_model_message, thinking_level_sent, unverified_model_notice,
};
use kiana_config::models::resolver::resolve_configured_default_model;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_config::trust::project_trust::AppMode;
use kiana_session::agent_session_runtime::AgentSessionRuntimeError;
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;

fn explicit_provider(
    parsed: &Args,
    runtime: &ModelRuntime,
) -> Result<Option<String>, AgentSessionRuntimeError> {
    let model = js_truthy(parsed.model.as_deref());
    if let Some(id) = js_truthy(parsed.provider.as_deref()) {
        if model.is_none() && parsed.list_models.is_none() {
            return Ok(None);
        }
        return Ok(Some(
            named_provider(runtime, id).unwrap_or_else(|| id.to_owned()),
        ));
    }
    let Some(text) = model.map(str::trim) else {
        return Ok(None);
    };
    let Some((id, suffix)) = super::super::runtime_models::provider_prefix(runtime, text) else {
        return Ok(None);
    };
    // A literal ID published by a second account cannot silently re-route a key.
    // Unconfigured seed catalogs alone must not shadow a known provider/model.
    let known = runtime.get_model(&id, suffix).is_some()
        || suffix
            .rsplit_once(':')
            .is_some_and(|(name, _)| runtime.get_model(&id, name).is_some());
    let conflict = runtime.get_models(None).iter().any(|m| {
        !m.provider.eq_ignore_ascii_case(&id)
            && (m.id.eq_ignore_ascii_case(text)
                || text
                    .rsplit_once(':')
                    .is_some_and(|(id, _)| m.id.eq_ignore_ascii_case(id)))
            && (!known || runtime.has_configured_auth(&m.provider))
    });
    if conflict {
        return Err(AgentSessionRuntimeError::Other(
            "Ambiguous --model for a temporary key. Specify --provider and --model separately."
                .into(),
        ));
    }
    Ok(Some(id))
}

pub(super) async fn session_models(
    captures: &CreateRuntimeCaptures,
    runtime: &ModelRuntime,
    settings: &SettingsManager,
    has_existing_session: bool,
) -> Result<BuiltSessionOptions, AgentSessionRuntimeError> {
    let parsed = &captures.parsed;
    if parsed.help || parsed.version {
        return Ok(build_session_options(
            parsed,
            &[],
            has_existing_session,
            false,
            None,
            runtime,
            settings,
        ));
    }
    let store = captures.temporary_credentials.as_deref();
    let key = captures
        .temporary_api_key
        .as_ref()
        .map(|k| k.as_str())
        .or(parsed.api_key.as_deref())
        .and_then(|key| js_truthy(Some(key)));
    let early = if key.is_some() {
        explicit_provider(parsed, runtime)?
    } else {
        None
    };
    if parsed.list_models.is_some() && key.is_some() && early.is_none() && !parsed.help {
        return Err(AgentSessionRuntimeError::Other(
            "Use --provider NAME with --list-models and a temporary key.".into(),
        ));
    }
    if let Some((key, provider)) = key.zip(early.as_deref()) {
        set_inline_api_key(runtime, store, provider, key).await?;
    }
    if key.is_none() || early.is_some() {
        discover_startup_models(
            parsed,
            runtime,
            early.as_deref(),
            captures.app_mode,
            &captures.output,
        )
        .await;
    }
    let scope = resolve_runtime_model_scope(parsed, settings, runtime, &captures.output).await?;
    let mut built = build_session_options(
        parsed,
        &scope,
        has_existing_session,
        key.is_some(),
        early.as_deref(),
        runtime,
        settings,
    );
    apply_startup_model_guard(
        parsed,
        runtime,
        settings,
        has_existing_session,
        captures.app_mode,
        &mut built,
    );
    let Some(key) = key else { return Ok(built) };
    if parsed.list_models.is_some() && early.is_some() {
        return Ok(built);
    }
    if built
        .diagnostics
        .iter()
        .any(|d| d.kind == DiagnosticKind::Error)
    {
        return Ok(built);
    }
    let Some(model) = built.model.as_ref() else {
        built.diagnostics.push(AgentSessionRuntimeDiagnostic::new(
            DiagnosticKind::Error,
            "--api-key requires a model to be specified via --model, --provider/--model, or --models",
        ));
        return Ok(built);
    };
    if let Some(provider) = early {
        if model.provider != provider {
            return Err(AgentSessionRuntimeError::Other(
                "Ambiguous --model for --api-key. Specify --provider and --model separately."
                    .into(),
            ));
        }
        return Ok(built);
    }

    // An unqualified model or scope can identify its provider only after resolution.
    set_inline_api_key(runtime, store, &model.provider, key).await?;
    discover_startup_models(
        parsed,
        runtime,
        Some(&model.provider),
        captures.app_mode,
        &captures.output,
    )
    .await;
    if let Some(updated) = runtime.get_model(&model.provider, &model.id) {
        built.model = Some(updated);
    } else if runtime.has_account_catalog(&model.provider) {
        built.diagnostics.push(AgentSessionRuntimeDiagnostic::new(
            DiagnosticKind::Error,
            format!(
                "Model \"{}\" is absent from the account catalog for \"{}\". Use --list-models.",
                model.id, model.provider
            ),
        ));
        built.model = None;
    }
    Ok(built)
}

async fn set_inline_api_key(
    runtime: &ModelRuntime,
    temporary_store: Option<&dyn CredentialStore>,
    provider: &str,
    api_key: &str,
) -> Result<(), AgentSessionRuntimeError> {
    let options = AuthOperationOptions::default();
    let Some(store) = temporary_store else {
        return runtime
            .set_runtime_api_key(provider, api_key, options)
            .await
            .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()));
    };
    let key = SecretString::from(api_key.to_owned());
    let saved = store
        .modify(
            provider,
            Box::new(move |previous| {
                previous.into_iter().for_each(clear_credential);
                Box::pin(async move {
                    Ok(Some(Credential::ApiKey(ApiKeyCredential {
                        key: Some(key.into_inner()),
                        ..Default::default()
                    })))
                })
            }),
            options,
        )
        .await
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    saved.into_iter().for_each(clear_credential);
    runtime
        .refresh(ModelsRefreshOptions {
            allow_network: Some(false),
            ..Default::default()
        })
        .await
        .map(|_| ())
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))
}

fn push_warning_once(built: &mut BuiltSessionOptions, message: String) {
    if !built
        .diagnostics
        .iter()
        .any(|d| d.kind == DiagnosticKind::Warning && d.message == message)
    {
        built.diagnostics.push(AgentSessionRuntimeDiagnostic::new(
            DiagnosticKind::Warning,
            message,
        ));
    }
}

/// 显式型号命中运行时目录就直接使用；未命中时按推断的原名发并提示未核对，账号目录已取到
/// 但缺失时报错（非交互退出 1）或留空交给用户在界面里选（交互模式不发请求）。
fn apply_startup_model_guard(
    parsed: &Args,
    runtime: &ModelRuntime,
    settings: &SettingsManager,
    has_existing_session: bool,
    app_mode: AppMode,
    built: &mut BuiltSessionOptions,
) {
    let interactive = app_mode == AppMode::Interactive;
    if parsed.help || parsed.version {
        return;
    }
    if js_truthy(parsed.model.as_deref()).is_some() {
        let mut found_in_runtime = false;
        let mut warning = None;
        if let Some(model) = built.model.as_mut() {
            if runtime.get_model(&model.provider, &model.id).is_some() {
                found_in_runtime = true;
                let requested = parsed
                    .thinking
                    .or(built.thinking_level)
                    .unwrap_or(ModelThinkingLevel::Off);
                if !thinking_level_sent(model, requested) {
                    warning = Some(format!(
                        "Model \"{}\" does not support thinking level {requested:?}; {UNMAPPED_THINKING_NOTICE}.",
                        model.id
                    ));
                }
            } else {
                let candidates = runtime.get_models(None);
                let template = family_thinking_template(&model.provider, &model.id, &candidates);
                let inferred = template.is_some();
                if let Some(template) = template {
                    apply_family_thinking(template, model);
                }
                let requested = parsed
                    .thinking
                    .or(built.thinking_level)
                    .unwrap_or(ModelThinkingLevel::Off);
                if requested != ModelThinkingLevel::Off && !inferred {
                    model.reasoning = Some(false);
                }
                let sent = inferred && thinking_level_sent(model, requested);
                warning = Some(unverified_model_notice(&model.id, sent, requested));
            }
        }
        if let Some(message) = warning {
            push_warning_once(built, message);
        }
        if found_in_runtime {
            return;
        }
        if built.model.is_none() && interactive {
            built.defer_model_selection = true;
            for diagnostic in &mut built.diagnostics {
                if diagnostic.kind == DiagnosticKind::Error
                    && (diagnostic
                        .message
                        .contains("is absent from the account catalog")
                        || diagnostic.message.contains(" not found"))
                {
                    diagnostic.kind = DiagnosticKind::Warning;
                }
            }
        }
        return;
    }
    if has_existing_session || !built.scoped_models.is_empty() || built.model.is_some() {
        return;
    }
    apply_saved_default(parsed, runtime, settings, interactive, built);
}

fn apply_saved_default(
    parsed: &Args,
    runtime: &ModelRuntime,
    settings: &SettingsManager,
    interactive: bool,
    built: &mut BuiltSessionOptions,
) {
    let (Some(provider), Some(model_id)) = (
        settings.get_default_provider(),
        settings.get_default_model(),
    ) else {
        return;
    };
    if provider.is_empty() || model_id.is_empty() {
        return;
    }
    let requested = parsed.thinking.or_else(|| {
        settings
            .get_model_thinking_level(&provider, &model_id)
            .or(settings.get_default_thinking_level())
    });
    let Some(resolved) = resolve_configured_default_model(
        &provider,
        &model_id,
        requested,
        None,
        runtime,
        Some(&settings.get_settings()),
    ) else {
        return;
    };
    match resolved.model {
        Some(model) => {
            let thinking = parsed.thinking.unwrap_or(resolved.thinking_level);
            built.model = Some(model);
            built.thinking_level = Some(thinking);
            if let Some(warning) = resolved.fallback_message {
                push_warning_once(built, warning);
            }
        }
        None => {
            let message = resolved.fallback_message.unwrap_or_else(|| {
                missing_model_message(&provider, &model_id, &runtime.get_models(None))
            });
            built.model = None;
            built.thinking_level = Some(ModelThinkingLevel::Off);
            built.defer_model_selection = interactive;
            let kind = if interactive {
                DiagnosticKind::Warning
            } else {
                DiagnosticKind::Error
            };
            built
                .diagnostics
                .push(AgentSessionRuntimeDiagnostic::new(kind, message));
        }
    }
}

/// Preserve whether a startup choice came from an explicit CLI selection.
pub(super) fn takeover_sources(parsed: &Args, thinking_from_model: bool) -> (bool, bool) {
    (
        js_truthy(parsed.model.as_deref()).is_some(),
        parsed.thinking.is_some() || thinking_from_model,
    )
}

#[cfg(test)]
mod tests {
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
        .unwrap()
    }

    #[tokio::test]
    async fn startup_default_respects_effective_thinking_settings() {
        use ModelThinkingLevel::{High, Low, Medium, Off};
        let runtime = offline_runtime().await;
        runtime
            .set_runtime_api_key("openai", "fixture", Default::default())
            .await
            .unwrap();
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
}
