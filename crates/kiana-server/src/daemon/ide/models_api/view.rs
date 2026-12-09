//! Projects the effective model catalog and redacted configuration for IDE clients.

use std::collections::{BTreeMap, BTreeSet};

use kiana_ai::env_api_keys::get_api_key_env_vars;
use kiana_ai::models::thinking::EXTENDED_THINKING_LEVELS;
use kiana_ai::types::{AnyModel, Model, ModelThinkingLevel};
use kiana_config::models::config_file::{
    ModelConfigDiagnostic, ModelsJsonAuth, ModelsJsonProvider,
};
use kiana_config::models::remote_catalog::effective_thinking_budget;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::resolve_config_value::{get_config_value_env_var_names, resolve_config_value};
use kiana_core::artifact_store::redact_secrets;
use serde_json::{Value, json};

use super::overlay;

pub(super) fn catalog(runtime: &ModelRuntime, document: Option<&Value>) -> Value {
    let mut providers = BTreeMap::new();
    let mut models = Vec::new();
    let mut credentials = BTreeSet::new();
    if let Some(document) = document {
        add_body_credentials(document, false, &mut credentials);
    }
    for provider in runtime.get_providers() {
        let id = provider.id();
        let writable = overlay::provider(document, id);
        let config = runtime.model_provider_config(id);
        add_credentials(id, config.as_deref(), &mut credentials);
        add_provider_headers(provider.headers(), &mut credentials);
        let model_rows = provider.get_all_models();
        for model in &model_rows {
            add_model_credentials(model.model(), &mut credentials);
        }
        let first = model_rows.first().map(AnyModel::model);
        providers.insert(
            id.to_owned(),
            provider_row(
                id,
                provider.name(),
                provider.base_url(),
                first,
                config.as_deref(),
                writable.is_some(),
                runtime.has_configured_auth(id),
            ),
        );
        models.extend(
            model_rows
                .iter()
                .map(|model| model_row(runtime, model, writable)),
        );
    }
    for id in runtime.model_config_provider_ids() {
        if providers.contains_key(&id) {
            continue;
        }
        let config = runtime.model_provider_config(&id);
        add_credentials(&id, config.as_deref(), &mut credentials);
        providers.insert(
            id.clone(),
            provider_row(
                &id,
                &id,
                None,
                None,
                config.as_deref(),
                overlay::provider(document, &id).is_some(),
                false,
            ),
        );
    }
    let diagnostics: Vec<Value> = runtime
        .model_config_diagnostics()
        .into_iter()
        .map(diagnostic)
        .collect();
    let mut view = json!({
        "providers": providers.into_values().collect::<Vec<_>>(),
        "models": models,
        "diagnostics": diagnostics,
    });
    scrub_strings(&mut view, &credentials);
    view
}

fn provider_row(
    id: &str,
    label: &str,
    endpoint: Option<&str>,
    first: Option<&Model>,
    config: Option<&ModelsJsonProvider>,
    configured: bool,
    credentials: bool,
) -> Value {
    json!({
        "id": id,
        "label": config.and_then(|config| config.name.as_deref()).unwrap_or(label),
        "baseUrl": config.and_then(|config| config.base_url.as_deref())
            .or(endpoint).or(first.map(|model| model.base_url.as_str())).map(public_endpoint),
        "api": config.and_then(|config| config.api.as_deref())
            .or(first.map(|model| model.api.as_str())),
        "configured": configured,
        "hasCredential": if matches!(config.and_then(|config| config.auth.as_ref()), Some(ModelsJsonAuth::None)) {
            false
        } else {
            credentials || config.is_some_and(|config| config.api_key.is_some() || config.auth.is_some() || config.oauth.is_some())
        },
        "discoverModels": config.and_then(|config| config.discover_models).unwrap_or(true),
    })
}

fn model_row(runtime: &ModelRuntime, entry: &AnyModel, writable: Option<&Value>) -> Value {
    let model = entry.model();
    let mut extra = json!(model.sampling_params.as_ref().cloned().unwrap_or_default());
    redact_extra_body(&mut extra);
    json!({
        "provider":model.provider,
        "id":model.id,
        "displayName":model.name,
        "api":model.api,
        "source":runtime.model_catalog_source(&model.provider, &model.id),
        "configured": overlay::has_model(writable, &model.id),
        "modelType":entry.model_type(),
        "contextWindow":model.context_window,
        "maxOutputTokens":model.max_tokens,
        "reasoning":model.reasoning.unwrap_or(false),
        "thinking":{
            "budgets":model.thinking_budgets().unwrap_or_default(),
            "effectiveBudgets":effective_budgets(model),
        },
        "costPerMillion":model.cost,
        "extraBody":extra,
    })
}

fn effective_budgets(model: &Model) -> BTreeMap<ModelThinkingLevel, u64> {
    EXTENDED_THINKING_LEVELS
        .into_iter()
        .map(|requested| {
            (
                requested,
                effective_thinking_budget(model, requested).unwrap_or(0),
            )
        })
        .collect()
}

fn diagnostic(item: ModelConfigDiagnostic) -> Value {
    let message = if item.location == "file" {
        // JSON parse diagnostics may quote excerpts from an unreadable credential file.
        "The model configuration file could not be read or parsed".to_owned()
    } else {
        item.message
    };
    json!({
        "file": item.file.to_string_lossy(),
        "provider_id": item.provider_id,
        "model_id": item.model_id,
        "location": item.location,
        "message": message,
    })
}

fn public_endpoint(raw: &str) -> String {
    let display = raw.split(['?', '#']).next().unwrap_or_default();
    let Some((scheme, rest)) = display.split_once("://") else {
        return display.to_owned();
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    match authority.rsplit_once('@') {
        Some((_, host)) if path.is_empty() => format!("{scheme}://{host}"),
        Some((_, host)) => format!("{scheme}://{host}/{path}"),
        None => display.to_owned(),
    }
}

pub(super) fn redact_provider(runtime: &ModelRuntime, id: &str, value: &mut Value) {
    let mut credentials = BTreeSet::new();
    add_credentials(
        id,
        runtime.model_provider_config(id).as_deref(),
        &mut credentials,
    );
    if let Some(provider) = runtime.get_provider(id) {
        add_provider_headers(provider.headers(), &mut credentials);
        for model in provider.get_all_models() {
            add_model_credentials(model.model(), &mut credentials);
        }
    }
    scrub_strings(value, &credentials);
}

fn add_credentials(
    id: &str,
    config: Option<&ModelsJsonProvider>,
    credentials: &mut BTreeSet<String>,
) {
    credentials.extend(
        get_api_key_env_vars(id)
            .into_iter()
            .flatten()
            .filter_map(|name| std::env::var(name).ok())
            .filter(|key| !key.is_empty()),
    );
    if let Some(config) = config {
        if let Some(key) = &config.api_key {
            add_secret(key, credentials);
        }
        if let Some(ModelsJsonAuth::Env { var }) = &config.auth {
            credentials.extend(std::env::var(var).ok().filter(|value| !value.is_empty()));
        }
        add_headers(
            config
                .headers
                .iter()
                .flatten()
                .map(|(key, value)| (key.as_str(), value.as_str())),
            credentials,
        );
        if let Some(models) = &config.models {
            for model in models {
                add_headers(
                    model
                        .headers
                        .iter()
                        .flatten()
                        .map(|(key, value)| (key.as_str(), value.as_str())),
                    credentials,
                );
            }
        }
        if let Some(models) = &config.model_overrides {
            for model in models.values() {
                add_headers(
                    model
                        .headers
                        .iter()
                        .flatten()
                        .map(|(key, value)| (key.as_str(), value.as_str())),
                    credentials,
                );
            }
        }
    }
}

fn add_model_credentials(model: &Model, credentials: &mut BTreeSet<String>) {
    add_headers(
        model
            .headers
            .iter()
            .flatten()
            .map(|(key, value)| (key.as_str(), value.as_str())),
        credentials,
    );
    for (key, value) in model.sampling_params.iter().flatten() {
        add_body_credentials(value, secret_key(key), credentials);
    }
}

fn add_body_credentials(value: &Value, sensitive: bool, credentials: &mut BTreeSet<String>) {
    match value {
        Value::String(text) if sensitive => add_secret(text, credentials),
        Value::Object(fields) => {
            if fields.get("kind").and_then(Value::as_str) == Some("env")
                && let Some(name) = fields.get("var").and_then(Value::as_str)
            {
                credentials.extend(std::env::var(name).ok().filter(|value| !value.is_empty()));
            }
            for (key, value) in fields {
                add_body_credentials(value, sensitive || secret_key(key), credentials);
            }
        }
        Value::Array(items) => {
            for value in items {
                add_body_credentials(value, sensitive, credentials);
            }
        }
        _ => {}
    }
}

fn add_provider_headers(
    headers: Option<&kiana_ai::types::ProviderHeaders>,
    credentials: &mut BTreeSet<String>,
) {
    add_headers(
        headers
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| Some((key.as_str(), value.as_deref()?))),
        credentials,
    );
}

fn add_headers<'a>(
    headers: impl IntoIterator<Item = (&'a str, &'a str)>,
    credentials: &mut BTreeSet<String>,
) {
    for (key, value) in headers {
        if secret_key(key) || !get_config_value_env_var_names(value).is_empty() {
            add_secret(value, credentials);
        }
    }
}

fn add_secret(raw: &str, credentials: &mut BTreeSet<String>) {
    if !raw.is_empty() {
        credentials.insert(raw.to_owned());
    }
    if let Some(value) = resolve_config_value(raw, None).filter(|value| !value.is_empty()) {
        if let Some((scheme, token)) = value.split_once(' ')
            && ["bearer", "basic"]
                .iter()
                .any(|key| scheme.eq_ignore_ascii_case(key))
            && !token.trim().is_empty()
        {
            credentials.insert(token.trim().to_owned());
        }
        credentials.insert(value);
    }
    for variable in get_config_value_env_var_names(raw) {
        credentials.extend(
            std::env::var(variable)
                .ok()
                .filter(|value| !value.is_empty()),
        );
    }
}

const REDACTED: &str = "[REDACTED]";

pub(super) fn restore_redacted(value: &mut Value, previous: Option<&Value>) -> bool {
    match value {
        Value::String(text) if text.contains("[REDACTED") => {
            let Some(original) = previous else {
                return false;
            };
            *value = original.clone();
        }
        Value::Object(fields) => {
            fields.retain(|key, value| {
                restore_redacted(value, previous.and_then(|body| body.get(key)))
            });
        }
        Value::Array(items) => {
            let mut index = 0;
            items.retain_mut(|item| {
                let keep = restore_redacted(item, previous.and_then(|body| body.get(index)));
                index += 1;
                keep
            });
        }
        _ => {}
    }
    true
}

fn scrub_strings(value: &mut Value, credentials: &BTreeSet<String>) {
    match value {
        Value::String(text) => *text = scrub_text(text, credentials),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| scrub_strings(item, credentials)),
        Value::Object(fields) => {
            if let Some(extra_body) = fields.get_mut("extraBody") {
                scrub_extra_keys(extra_body, credentials);
            }
            fields
                .values_mut()
                .for_each(|item| scrub_strings(item, credentials));
        }
        _ => {}
    }
}

fn scrub_text(text: &str, credentials: &BTreeSet<String>) -> String {
    let mut text = text.to_owned();
    for key in credentials.iter().rev() {
        if text.trim_matches(['\'', '"']) == key || key.len() >= 4 && text.contains(key) {
            text = text.replace(key, REDACTED);
        }
    }
    redact_secrets(&text).0
}

fn scrub_extra_keys(value: &mut Value, credentials: &BTreeSet<String>) {
    match value {
        Value::Object(fields) => fields.retain(|key, value| {
            if scrub_text(key, credentials) != *key {
                return false;
            }
            scrub_extra_keys(value, credentials);
            true
        }),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| scrub_extra_keys(item, credentials)),
        _ => {}
    }
}

fn redact_extra_body(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if secret_key(key) {
                    *value = json!(REDACTED);
                } else {
                    redact_extra_body(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_extra_body),
        _ => {}
    }
}

fn secret_key(key: &str) -> bool {
    let simple = key.to_ascii_lowercase().replace(['-', '_'], "");
    [
        "apikey",
        "password",
        "secret",
        "accesstoken",
        "refreshtoken",
        "sessiontoken",
        "authtoken",
        "authorization",
        "credential",
    ]
    .iter()
    .any(|name| simple.ends_with(name))
        || matches!(simple.as_str(), "token" | "bearer" | "cookie" | "headers")
}
