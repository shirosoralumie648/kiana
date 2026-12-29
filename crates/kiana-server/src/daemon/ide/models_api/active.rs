//! Reads, resolves, and updates the active model selection for an IDE space.

use std::path::{Path, PathBuf};
use std::time::Duration;

use hyper::StatusCode;
use kiana_ai::models::ModelsRefreshOptions;
use kiana_ai::models::thinking::{clamp_thinking_level_with_info, get_supported_thinking_levels};
use kiana_ai::types::{ModelThinkingLevel, ModelType};
use kiana_config::models::remote_catalog::effective_thinking_budget;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

use crate::event_feed::{EventChannel, EventFeed};

use super::{Edit, IdeError, overlay, view};

const LOCAL_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const LOCAL_PROBE_MAX_BYTES: u64 = 256 * 1024;
const HOST_SYNC_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) struct ActiveSelection {
    pub(super) provider: String,
    pub(super) model_id: String,
    pub(super) thinking_level: ModelThinkingLevel,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetActiveRequest {
    #[serde(alias = "provider_id")]
    pub(super) provider: String,
    #[serde(alias = "model")]
    pub(super) model_id: String,
    #[serde(default)]
    pub(super) thinking_level: Option<ModelThinkingLevel>,
    #[serde(default)]
    apply_to: ApplyTo,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ApplyTo {
    #[default]
    All,
    Unconfigured,
}

struct LocalCandidate {
    id: &'static str,
    label: &'static str,
    port: u16,
}

const LOCAL_CANDIDATES: [LocalCandidate; 2] = [
    LocalCandidate {
        id: "ollama",
        label: "Ollama",
        port: 11434,
    },
    LocalCandidate {
        id: "lmstudio",
        label: "LM Studio",
        port: 1234,
    },
];

pub(super) async fn get_active(
    runtime: &ModelRuntime,
    cached: Option<ActiveSelection>,
) -> Result<Value, IdeError> {
    let agent_dir = resolve_agent_dir(runtime);
    let (default_provider, default_model, default_thinking) =
        read_persisted_defaults(agent_dir).await?;
    let (provider, model_id, requested_thinking) = match (default_provider, default_model) {
        (Some(provider), Some(model_id)) => (
            Some(provider),
            Some(model_id),
            default_thinking.unwrap_or(ModelThinkingLevel::Off),
        ),
        _ => match cached {
            Some(selection) => (
                Some(selection.provider),
                Some(selection.model_id),
                selection.thinking_level,
            ),
            None => (
                None,
                None,
                default_thinking.unwrap_or(ModelThinkingLevel::Off),
            ),
        },
    };
    build_active_response(runtime, provider, model_id, requested_thinking).await
}

pub(super) async fn set_active(
    runtime: &ModelRuntime,
    request: SetActiveRequest,
    cancel: &CancellationToken,
    feed: &EventFeed,
) -> Result<(ActiveSelection, Value), IdeError> {
    let (provider, model_id, model) = resolve_chat_model(runtime, &request).await?;
    let agent_dir = resolve_agent_dir(runtime);
    let requested_thinking = match request.thinking_level {
        Some(level) => level,
        None => read_persisted_defaults(agent_dir.clone())
            .await?
            .2
            .unwrap_or(ModelThinkingLevel::Off),
    };
    let synced = sync_live_sessions(
        runtime,
        &provider,
        &model_id,
        Some(requested_thinking),
        request.apply_to,
        cancel,
        feed,
    )
    .await?;
    let effective_thinking = synced
        .unwrap_or_else(|| clamp_thinking_level_with_info(&model, requested_thinking).effective);
    // Do not change the saved defaults when the host rejected or did not acknowledge a switch.
    persist_defaults(
        agent_dir,
        provider.clone(),
        model_id.clone(),
        requested_thinking,
    )
    .await?;
    let budget_tokens = effective_thinking_budget(&model, requested_thinking);
    let mut effort_event = json!({
        "provider": provider,
        "model": model_id,
        "requested": requested_thinking,
        "effective": effective_thinking,
        "clamped": effective_thinking != requested_thinking,
        "budget_tokens": budget_tokens,
    });
    view::redact_provider(runtime, &provider, &mut effort_event);
    if synced.is_some() {
        let _ = feed.publish(EventChannel::Durable, "model.effort_applied", &effort_event);
    }
    let supported = get_supported_thinking_levels(&model);
    let selection = ActiveSelection {
        provider: provider.clone(),
        model_id: model_id.clone(),
        thinking_level: requested_thinking,
    };
    let mut response = json!({
        "provider": provider,
        "model_id": model_id,
        "thinking_level": requested_thinking,
        "effective_thinking": effective_thinking,
        "clamped": effective_thinking != requested_thinking,
        "budget_tokens": budget_tokens,
        "live_applied": synced.is_some(),
        "configured": true,
        "available": true,
        "supported_thinking_levels": supported,
    });
    view::redact_provider(runtime, &selection.provider, &mut response);
    Ok((selection, response))
}

async fn resolve_chat_model(
    runtime: &ModelRuntime,
    request: &SetActiveRequest,
) -> Result<(String, String, kiana_ai::types::Model), IdeError> {
    let provider = request.provider.trim().to_owned();
    let model_id = request.model_id.trim().to_owned();
    if provider.is_empty()
        || model_id.is_empty()
        || provider.chars().any(char::is_control)
        || model_id.chars().any(char::is_control)
    {
        return Err(IdeError::invalid(
            "A valid provider and model_id are required",
        ));
    }
    runtime
        .refresh(ModelsRefreshOptions {
            allow_network: Some(false),
            providers: Some(vec![provider.clone()]),
            ..ModelsRefreshOptions::default()
        })
        .await
        .map_err(|_| {
            IdeError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "E_MODEL_REFRESH",
                "Failed to refresh the model catalog before activating the selected model",
            )
        })?;
    let model = runtime
        .get_model_of_type(ModelType::Chat, &provider, &model_id)
        .ok_or_else(|| {
            IdeError::with_message(
                StatusCode::NOT_FOUND,
                "E_MODEL_NOT_FOUND",
                format!("Unknown chat model '{provider}/{model_id}'"),
            )
        })?;
    match runtime.check_auth(&provider, Default::default()).await {
        Ok(Some(_)) => Ok((provider, model_id, model)),
        Ok(None) => Err(IdeError::with_message(
            StatusCode::BAD_REQUEST,
            "E_MODEL_AUTH",
            format!(
                "No API key or credential is configured for provider '{provider}'. Add credentials or configure a local endpoint with no auth."
            ),
        )),
        Err(error) => {
            let mut value = json!({ "message": error.message });
            view::redact_provider(runtime, &provider, &mut value);
            let message = value["message"]
                .as_str()
                .unwrap_or("Provider authentication check failed")
                .to_owned();
            Err(IdeError::with_message(
                StatusCode::BAD_REQUEST,
                "E_MODEL_AUTH",
                message,
            ))
        }
    }
}

pub(super) async fn detect_local(runtime: &ModelRuntime) -> Result<Value, IdeError> {
    let (ollama, lmstudio) = tokio::join!(
        probe_local_candidate(&LOCAL_CANDIDATES[0]),
        probe_local_candidate(&LOCAL_CANDIDATES[1]),
    );
    let mut detected = Vec::new();
    for (candidate, models) in [
        (&LOCAL_CANDIDATES[0], ollama),
        (&LOCAL_CANDIDATES[1], lmstudio),
    ] {
        let Some(models) = models else {
            continue;
        };
        let base_url = format!("http://127.0.0.1:{}/v1", candidate.port);
        if let Some(path) = runtime.models_json_path().map(Path::new) {
            register_local_provider(runtime, path, candidate, &base_url).await?;
        }
        let _ = runtime.discover_models(candidate.id).await;
        detected.push(json!({
            "provider": candidate.id,
            "label": candidate.label,
            "baseUrl": base_url,
            "models": models,
        }));
    }
    let user_config = match runtime.models_json_path() {
        Some(path) => overlay::read(Path::new(path)).await.ok(),
        None => None,
    };
    let catalog = view::catalog(runtime, user_config.as_ref());
    Ok(json!({
        "detected": detected,
        "catalog": catalog,
    }))
}

async fn register_local_provider(
    runtime: &ModelRuntime,
    path: &Path,
    candidate: &LocalCandidate,
    base_url: &str,
) -> Result<(), IdeError> {
    let _file_lock = overlay::lock(path).await?;
    let document = overlay::read(path).await?;
    let already_configured = overlay::provider(Some(&document), candidate.id).is_some();
    let configured = runtime.model_provider_config(candidate.id);
    let registered = runtime.get_provider(candidate.id).is_some();
    if !already_configured {
        let edit = if registered || configured.is_some() {
            Edit::Update
        } else {
            Edit::Create
        };
        let patch = json!({
            "label": candidate.label,
            "api": "openai-completions",
            "baseUrl": base_url,
            "auth": { "kind": "none" },
            "discoverModels": true,
        });
        let updated = overlay::edit(
            document,
            candidate.id,
            edit,
            Some(patch),
            configured.as_deref(),
            registered,
            |_| Default::default(),
        )?;
        overlay::write(path.to_owned(), updated).await?;
    }
    runtime
        .refresh(ModelsRefreshOptions {
            allow_network: Some(false),
            providers: Some(vec![candidate.id.to_owned()]),
            ..ModelsRefreshOptions::default()
        })
        .await
        .map_err(|_| {
            IdeError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "E_MODEL_REFRESH",
                "Local provider was detected, but the model catalog refresh failed",
            )
        })?;
    Ok(())
}

async fn probe_local_candidate(candidate: &LocalCandidate) -> Option<Vec<String>> {
    let addr = ("127.0.0.1", candidate.port);
    let mut stream = tokio::time::timeout(LOCAL_PROBE_TIMEOUT, TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;
    let request = format!(
        "GET /v1/models HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nAccept: application/json\r\n\r\n",
        candidate.port
    );
    tokio::time::timeout(LOCAL_PROBE_TIMEOUT, stream.write_all(request.as_bytes()))
        .await
        .ok()?
        .ok()?;
    let mut raw = Vec::new();
    tokio::time::timeout(
        LOCAL_PROBE_TIMEOUT,
        (&mut stream)
            .take(LOCAL_PROBE_MAX_BYTES)
            .read_to_end(&mut raw),
    )
    .await
    .ok()?
    .ok()?;
    let text = String::from_utf8_lossy(&raw);
    let (headers, body) = text.split_once("\r\n\r\n")?;
    let status = headers.lines().next()?;
    if !status.contains(" 200") {
        return None;
    }
    let parsed: Value = serde_json::from_str(body.trim()).ok()?;
    let items = parsed["data"]
        .as_array()
        .or_else(|| parsed["models"].as_array())?;
    let ids = items
        .iter()
        .filter_map(|item| {
            item["id"]
                .as_str()
                .or_else(|| item["name"].as_str())
                .map(str::to_owned)
        })
        .collect();
    Some(ids)
}

async fn sync_live_sessions(
    runtime: &ModelRuntime,
    provider: &str,
    model_id: &str,
    thinking_level: Option<ModelThinkingLevel>,
    apply_to: ApplyTo,
    cancel: &CancellationToken,
    feed: &EventFeed,
) -> Result<Option<ModelThinkingLevel>, IdeError> {
    if feed.subscriber_count() == 0 {
        return Ok(None);
    }
    let request_id = uuid::Uuid::new_v4().simple().to_string();
    let ack = feed.subscribe(None).subscription;
    let payload = json!({
        "request_id": request_id,
        "provider": provider,
        "model_id": model_id,
        "thinking_level": thinking_level,
        "unconfigured_only": apply_to == ApplyTo::Unconfigured,
    });
    let unconfirmed = || {
        IdeError::with_message(
            StatusCode::GATEWAY_TIMEOUT,
            "E_MODEL_SYNC_TIMEOUT",
            "Live session model switch is unconfirmed. Defaults were not changed.",
        )
    };
    feed.publish(EventChannel::Volatile, "model.active_apply", &payload)
        .map_err(|_| unconfirmed())?;
    let deadline = tokio::time::Instant::now() + HOST_SYNC_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(unconfirmed());
        }
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(IdeError::invalid("Request cancelled")),
            event = tokio::time::timeout(remaining, ack.recv()) => match event {
                Ok(Some(event)) => event,
                _ => return Err(unconfirmed()),
            },
        };
        if next.event_type() != "model.active_applied" {
            continue;
        }
        let Ok(envelope) = next.payload() else {
            continue;
        };
        let data = &envelope["data"];
        if data["request_id"].as_str() != Some(request_id.as_str()) {
            continue;
        }
        if data["ok"] == true {
            if apply_to == ApplyTo::Unconfigured && data["applied"] == false {
                return Ok(None);
            }
            let effective = data
                .get("effective_thinking")
                .and_then(|value| serde_json::from_value(value.clone()).ok());
            return effective.map(Some).ok_or_else(unconfirmed);
        }
        let fallback = "Failed to apply active model to live session";
        let mut msg = json!({
            "message": data["error"].as_str().unwrap_or(fallback),
        });
        view::redact_provider(runtime, provider, &mut msg);
        return Err(IdeError::with_message(
            StatusCode::BAD_REQUEST,
            "E_MODEL_APPLY",
            msg["message"].as_str().unwrap_or(fallback).to_owned(),
        ));
    }
}

async fn build_active_response(
    runtime: &ModelRuntime,
    provider: Option<String>,
    model_id: Option<String>,
    requested_thinking: ModelThinkingLevel,
) -> Result<Value, IdeError> {
    let Some((provider, model_id)) = provider.zip(model_id) else {
        return Ok(json!({
            "provider": null,
            "model_id": null,
            "thinking_level": requested_thinking,
            "effective_thinking": requested_thinking,
            "clamped": false,
            "budget_tokens": null,
            "configured": false,
            "available": false,
            "supported_thinking_levels": [],
        }));
    };
    let model = runtime.get_model_of_type(ModelType::Chat, &provider, &model_id);
    let available = model.is_some()
        && runtime
            .check_auth(&provider, Default::default())
            .await
            .ok()
            .flatten()
            .is_some();
    let (effective_thinking, clamped, budget_tokens, supported) = match &model {
        Some(model) => {
            let clamp = clamp_thinking_level_with_info(model, requested_thinking);
            (
                clamp.effective,
                clamp.clamped,
                effective_thinking_budget(model, requested_thinking),
                get_supported_thinking_levels(model),
            )
        }
        None => (requested_thinking, false, None, Vec::new()),
    };
    let mut response = json!({
        "provider": provider,
        "model_id": model_id,
        "thinking_level": requested_thinking,
        "effective_thinking": effective_thinking,
        "clamped": clamped,
        "budget_tokens": budget_tokens,
        "configured": true,
        "available": available,
        "supported_thinking_levels": supported,
    });
    view::redact_provider(runtime, &provider, &mut response);
    Ok(response)
}

fn resolve_agent_dir(runtime: &ModelRuntime) -> PathBuf {
    runtime
        .models_json_path()
        .and_then(|path| Path::new(path).parent())
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(kiana_core::config::get_agent_dir)
}

async fn read_persisted_defaults(
    agent_dir: PathBuf,
) -> Result<(Option<String>, Option<String>, Option<ModelThinkingLevel>), IdeError> {
    tokio::task::spawn_blocking(move || {
        let dir = agent_dir.to_string_lossy();
        let settings = SettingsManager::create_with_options(
            &dir,
            &dir,
            SettingsManagerCreateOptions {
                project_trusted: Some(false),
            },
        );
        let provider = settings.get_default_provider();
        let model = settings.get_default_model();
        let level = provider
            .as_deref()
            .zip(model.as_deref())
            .and_then(|(provider, model)| settings.get_model_thinking_level(provider, model))
            .or_else(|| settings.get_default_thinking_level());
        (provider, model, level)
    })
    .await
    .map_err(|_| IdeError::internal())
}

async fn persist_defaults(
    agent_dir: PathBuf,
    provider: String,
    model_id: String,
    thinking_level: ModelThinkingLevel,
) -> Result<(), IdeError> {
    tokio::task::spawn_blocking(move || {
        let dir = agent_dir.to_string_lossy();
        let settings = SettingsManager::create_with_options(
            &dir,
            &dir,
            SettingsManagerCreateOptions {
                project_trusted: Some(false),
            },
        );
        settings
            .set_default_model_with_thinking(provider, model_id, thinking_level)
            .map_err(|_| {
                IdeError::with_message(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "E_SETTINGS_WRITE",
                    "Failed to persist the model selection. Live sessions may already use it.",
                )
            })
    })
    .await
    .map_err(|_| IdeError::internal())?
}
