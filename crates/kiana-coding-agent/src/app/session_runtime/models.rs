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
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::diagnostics::DiagnosticKind;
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
