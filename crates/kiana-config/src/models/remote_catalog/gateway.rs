//! Dynamic model lists served by inference providers.

use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    time::Duration,
};

use kiana_ai::auth::types::ModelAuth;
use kiana_ai::models::{ModelsStore, ModelsStoreEntry};
use kiana_ai::types::{AnyModel, Model, ModelInputModality, ModelType};
use reqwest::StatusCode;
use reqwest::header::{ETAG, HeaderMap, HeaderName, HeaderValue, IF_NONE_MATCH};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

pub(crate) const DEFAULT_PROBE_TIMEOUT_MS: u64 = 15_000;
const MAX_CATALOG_BYTES: usize = 8 * 1024 * 1024;
const MAX_CATALOG_PAGES: usize = 100;
const FETCHED_AT: &str = "fetched_at";

/// Model's highest-priority catalog source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelCatalogSource {
    Seed,
    Discovered,
    Override,
    Define,
}

impl ModelCatalogSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Seed => "seed",
            Self::Discovered => "discovered",
            Self::Override => "override",
            Self::Define => "define",
        }
    }
}

impl std::fmt::Display for ModelCatalogSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Result of checking the provider's current listing, or restoring its last usable listing.
#[derive(Debug, Clone, Serialize)]
pub struct DiscoveryResult {
    pub models: Vec<AnyModel>,
    pub fetched_at: i64,
    pub etag: Option<String>,
    pub offline: bool,
    pub warnings: Vec<String>,
}

/// Discovery errors omit request URLs, provider response bodies, and credential values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DiscoveryError {
    #[error("Provider does not exist")]
    UnknownProvider,
    #[error("Model discovery is disabled for this provider")]
    Disabled,
    #[error("Provider needs an HTTP or HTTPS model endpoint")]
    Endpoint,
    #[error("Network access is disabled")]
    Offline,
    #[error("Unable to resolve provider authentication")]
    Auth,
    #[error("Unable to connect to the provider's model endpoint")]
    Connect,
    #[error("The provider's model endpoint timed out")]
    Timeout,
    #[error("The provider's model endpoint returned HTTP {0}")]
    Status(u16),
    #[error("The provider returned an invalid model catalog")]
    InvalidCatalog,
    #[error("Unable to access models-store.json")]
    Store,
}

pub(in crate::models) struct GatewayCatalog {
    pub provider: String,
    pub api: String,
    base_url: Url,
    timeout_ms: u64,
}

impl GatewayCatalog {
    pub fn new(
        provider: &str,
        api: &str,
        base_url: &str,
        timeout_ms: Option<u64>,
    ) -> Result<Self, DiscoveryError> {
        let base_url = stream_url(base_url, api)?;
        Ok(Self {
            provider: provider.to_owned(),
            api: api.to_owned(),
            base_url,
            timeout_ms: timeout_ms
                .unwrap_or(DEFAULT_PROBE_TIMEOUT_MS)
                .clamp(1, 60_000),
        })
    }

    fn store_key(&self) -> String {
        // Namespace this cache separately from the Kiana service's built-in catalog.
        let digest = Sha256::digest(format!("{}\0{}", self.api, self.base_url));
        let mut key = format!("gateway:{}:", self.provider);
        for byte in digest {
            let _ = write!(key, "{byte:02x}");
        }
        key
    }

    pub async fn restore(
        &self,
        store: &dyn ModelsStore,
    ) -> Result<Option<DiscoveryResult>, DiscoveryError> {
        let entry = store
            .read(&self.store_key(), Default::default())
            .await
            .map_err(|_| DiscoveryError::Store)?;
        Ok(entry.map(|entry| self.project(entry, None)))
    }

    pub async fn refresh(
        &self,
        store: &dyn ModelsStore,
        seed: &[AnyModel],
        auth: Result<ModelAuth, DiscoveryError>,
    ) -> Result<DiscoveryResult, DiscoveryError> {
        let key = self.store_key();
        let cached = store
            .read(&key, Default::default())
            .await
            .map_err(|_| DiscoveryError::Store)?;
        let request = match auth {
            Ok(auth) => self.fetch(seed, &auth, cached.as_ref()).await,
            Err(error) => Err(error),
        };
        match request {
            Ok(entry) => {
                store
                    .write(&key, entry.clone(), Default::default())
                    .await
                    .map_err(|_| DiscoveryError::Store)?;
                Ok(self.project(entry, None))
            }
            Err(error) => cached
                .map(|entry| self.project(entry, Some(error)))
                .ok_or(error),
        }
    }

    async fn fetch(
        &self,
        seed: &[AnyModel],
        auth: &ModelAuth,
        cached: Option<&ModelsStoreEntry>,
    ) -> Result<ModelsStoreEntry, DiscoveryError> {
        let mut endpoint = match auth.base_url.as_deref() {
            Some(base) if !base.is_empty() => stream_url(base, &self.api)?,
            _ => self.base_url.clone(),
        };
        endpoint
            .path_segments_mut()
            .map_err(|_| DiscoveryError::Endpoint)?
            .push("models");
        crate::models::runtime::ModelRuntime::ensure_safe_probe_url(&endpoint)
            .await
            .map_err(|_| DiscoveryError::Endpoint)?;
        let client = kiana_core::http_dispatcher::redirect_manual_http_client()
            .map_err(|_| DiscoveryError::Connect)?;
        let headers = discovery_headers(&self.api, auth)?;
        let mut conditional_headers = headers.clone();
        if let Some(etag) = cached.and_then(|entry| entry.etag.as_deref()) {
            let etag = HeaderValue::from_str(etag).map_err(|_| DiscoveryError::InvalidCatalog)?;
            conditional_headers.insert(IF_NONE_MATCH, etag);
        }
        let timeout = Duration::from_millis(self.timeout_ms);
        let deadline = tokio::time::Instant::now() + timeout;
        let response = client
            .get(endpoint.clone())
            .headers(conditional_headers)
            .timeout(timeout)
            .send()
            .await
            .map_err(transport_error)?;
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|etag| etag.to_str().ok())
            .filter(|etag| !contains_credential(etag, auth))
            .map(str::to_owned);
        let now = super::now_ms();
        if response.status() == StatusCode::NOT_MODIFIED {
            let mut entry = cached.cloned().ok_or(DiscoveryError::InvalidCatalog)?;
            entry.checked_at = Some(now);
            entry.etag = etag.or(entry.etag);
            return Ok(entry);
        }
        if !response.status().is_success() {
            return Err(DiscoveryError::Status(response.status().as_u16()));
        }
        let (rows, paginated) = tokio::time::timeout_at(
            deadline,
            read_catalog_pages(&self.api, &client, &endpoint, &headers, response),
        )
        .await
        .map_err(|_| DiscoveryError::Timeout)??;
        let models = catalog_models(&rows, self, seed, auth)?;
        Ok(ModelsStoreEntry {
            models,
            checked_at: Some(now),
            // The first page's validator cannot validate subsequent pages.
            etag: etag.filter(|_| !paginated),
            extra: [(FETCHED_AT.to_owned(), Value::from(now))]
                .into_iter()
                .collect(),
            ..ModelsStoreEntry::default()
        })
    }

    fn project(&self, entry: ModelsStoreEntry, offline: Option<DiscoveryError>) -> DiscoveryResult {
        let inference_base_url = self.inference_base_url();
        let models = entry
            .models
            .into_iter()
            .map(|row| {
                let mut model = row.model().clone();
                model.base_url = inference_base_url.clone();
                match row.model_type() {
                    ModelType::Chat => AnyModel::Chat(model),
                    ModelType::Image => AnyModel::Image(model),
                    ModelType::Classifier => AnyModel::Classifier(model),
                }
            })
            .collect();
        DiscoveryResult {
            models,
            fetched_at: entry
                .extra
                .get(FETCHED_AT)
                .and_then(Value::as_i64)
                .unwrap_or_default(),
            etag: entry.etag,
            offline: offline.is_some(),
            warnings: offline.into_iter().map(|error| error.to_string()).collect(),
        }
    }

    fn inference_base_url(&self) -> String {
        let base_url = self.base_url.as_str();
        if self.api == "anthropic-messages" {
            // The Messages adapter adds /v1/messages to the inference base.
            base_url.strip_suffix("/v1").unwrap_or(base_url).to_owned()
        } else {
            base_url.to_owned()
        }
    }
}

fn contains_credential(value: &str, auth: &ModelAuth) -> bool {
    let matches = |credential: &str| {
        !credential.is_empty()
            && (value == credential || (credential.len() >= 4 && value.contains(credential)))
    };
    auth.api_key.as_deref().is_some_and(matches)
        || auth.headers.iter().flatten().any(|(name, credential)| {
            let name = name.to_ascii_lowercase();
            [
                "authorization",
                "cookie",
                "key",
                "token",
                "secret",
                "password",
                "signature",
                "credential",
            ]
            .into_iter()
            .any(|part| name.contains(part))
                && credential.as_deref().is_some_and(|credential| {
                    matches(credential) || credential.strip_prefix("Bearer ").is_some_and(matches)
                })
        })
}

fn stream_url(base: &str, api: &str) -> Result<Url, DiscoveryError> {
    let mut url = Url::parse(base).map_err(|_| DiscoveryError::Endpoint)?;
    if url.fragment().is_some()
        || url.query().is_some()
        || crate::models::runtime::ModelRuntime::validate_probe_url(&url).is_err()
    {
        return Err(DiscoveryError::Endpoint);
    }
    let path = url.path().trim_end_matches('/').trim_end_matches("/models");
    let version = path.rsplit('/').next().unwrap_or_default();
    let path = if version
        .strip_prefix('v')
        .and_then(|tail| tail.as_bytes().first())
        .is_some_and(u8::is_ascii_digit)
    {
        path.to_owned()
    } else if api == "google-generative-ai" {
        format!("{path}/v1beta")
    } else {
        format!("{path}/v1")
    };
    url.set_path(&path);
    Ok(url)
}

fn discovery_headers(api: &str, auth: &ModelAuth) -> Result<HeaderMap, DiscoveryError> {
    let (key_header, prefix) = match api {
        "anthropic-messages" => ("x-api-key", ""),
        "google-generative-ai" => ("x-goog-api-key", ""),
        _ => ("authorization", "Bearer "),
    };
    let mut headers = HeaderMap::new();
    if api == "anthropic-messages" {
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
    }
    if let Some(key) = auth.api_key.as_ref().filter(|key| !key.is_empty()) {
        let value =
            HeaderValue::from_str(&format!("{prefix}{key}")).map_err(|_| DiscoveryError::Auth)?;
        headers.insert(key_header, value);
    }
    for (name, value) in auth.headers.iter().flatten() {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| DiscoveryError::Auth)?;
        match value {
            Some(value) => {
                let value = HeaderValue::from_str(value).map_err(|_| DiscoveryError::Auth)?;
                headers.insert(name, value);
            }
            None => {
                headers.remove(name);
            }
        }
    }
    Ok(headers)
}

fn transport_error(error: reqwest::Error) -> DiscoveryError {
    if error.is_timeout() {
        DiscoveryError::Timeout
    } else {
        DiscoveryError::Connect
    }
}

async fn read_catalog(
    mut response: reqwest::Response,
    byte_limit: &mut usize,
) -> Result<Value, DiscoveryError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
        *byte_limit = byte_limit
            .checked_sub(chunk.len())
            .ok_or(DiscoveryError::InvalidCatalog)?;
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| DiscoveryError::InvalidCatalog)
}

async fn read_catalog_pages(
    api: &str,
    client: &reqwest::Client,
    endpoint: &Url,
    headers: &HeaderMap,
    mut response: reqwest::Response,
) -> Result<(Vec<Value>, bool), DiscoveryError> {
    let mut rows = Vec::new();
    let mut cursors = HashSet::new();
    let mut byte_limit = MAX_CATALOG_BYTES;
    for _ in 0..MAX_CATALOG_PAGES {
        if !response.status().is_success() {
            return Err(DiscoveryError::Status(response.status().as_u16()));
        }
        let mut page = read_catalog(response, &mut byte_limit).await?;
        let next = next_catalog_page(api, &page)?.map(|(param, cursor)| (param, cursor.to_owned()));
        let page_rows = match &mut page {
            Value::Object(fields) => {
                let field = if fields.contains_key("data") {
                    "data"
                } else {
                    "models"
                };
                fields.get_mut(field)
            }
            _ => Some(&mut page),
        }
        .and_then(Value::as_array_mut)
        .ok_or(DiscoveryError::InvalidCatalog)?;
        rows.append(page_rows);
        let Some((param, cursor)) = next else {
            return Ok((rows, !cursors.is_empty()));
        };
        if !cursors.insert(cursor.clone()) {
            break;
        }
        let mut page_url = endpoint.clone();
        page_url.query_pairs_mut().append_pair(param, &cursor);
        response = client
            .get(page_url)
            .headers(headers.clone())
            .send()
            .await
            .map_err(transport_error)?;
    }
    Err(DiscoveryError::InvalidCatalog)
}

fn next_catalog_page<'a>(
    api: &str,
    body: &'a Value,
) -> Result<Option<(&'static str, &'a str)>, DiscoveryError> {
    match api {
        "anthropic-messages" if body.get("has_more").and_then(Value::as_bool) == Some(true) => body
            .get("last_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(|id| Some(("after_id", id)))
            .ok_or(DiscoveryError::InvalidCatalog),
        "google-generative-ai" => Ok(body
            .get("nextPageToken")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(|token| ("pageToken", token))),
        _ => Ok(None),
    }
}

fn catalog_models(
    rows: &[Value],
    target: &GatewayCatalog,
    seed: &[AnyModel],
    auth: &ModelAuth,
) -> Result<Vec<AnyModel>, DiscoveryError> {
    let mut ids = HashSet::new();
    let seed: HashMap<_, _> = seed
        .iter()
        .map(|model| (model.model().id.as_str(), model))
        .collect();
    let models: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let id = row
                .get("id")
                .or_else(|| row.get("model"))
                .or_else(|| row.get("name"))?
                .as_str()?;
            let id = id
                .strip_prefix("models/")
                .filter(|_| target.api == "google-generative-ai")
                .unwrap_or(id);
            if id.trim().is_empty() || contains_credential(id, auth) || !ids.insert(id) {
                return None;
            }
            if let Some(methods) = row
                .get("supportedGenerationMethods")
                .and_then(Value::as_array)
                && !methods
                    .iter()
                    .any(|method| method == "generateContent" || method == "streamGenerateContent")
            {
                return None;
            }
            Some(model_from_row(row, id, target, seed.get(id).copied(), auth))
        })
        .collect();
    if !rows.is_empty()
        && models.is_empty()
        && !rows
            .iter()
            .any(|row| row.get("supportedGenerationMethods").is_some())
    {
        return Err(DiscoveryError::InvalidCatalog);
    }
    Ok(models)
}

fn model_from_row(
    row: &Value,
    id: &str,
    target: &GatewayCatalog,
    seed: Option<&AnyModel>,
    auth: &ModelAuth,
) -> AnyModel {
    let mut model = seed.map_or_else(Model::default, |entry| entry.model().clone());
    model.id = id.to_owned();
    model.provider = target.provider.clone();
    if model.api.is_empty() || model.model_type.is_none_or(|kind| kind == ModelType::Chat) {
        model.api.clone_from(&target.api);
    }
    model.base_url.clear();
    model.headers = None;
    model.name = ["display_name", "displayName", "name"]
        .into_iter()
        .find_map(|field| row.get(field).and_then(Value::as_str))
        .filter(|name| {
            !name.is_empty() && !name.starts_with("models/") && !contains_credential(name, auth)
        })
        .or_else(|| seed.map(|entry| entry.model().name.as_str()))
        .unwrap_or(id)
        .to_owned();
    model.context_window = positive_integer(
        row,
        &[
            "context_window",
            "context_length",
            "contextWindow",
            "inputTokenLimit",
            "max_input_tokens",
        ],
    )
    .or(model.context_window)
    .or(Some(8_192));
    model.max_tokens = positive_integer(
        row,
        &[
            "max_output_tokens",
            "max_completion_tokens",
            "maxOutputTokens",
            "outputTokenLimit",
            "max_tokens",
        ],
    )
    .or(model.max_tokens)
    .or(Some(4_096));
    let lower = id.to_ascii_lowercase();
    model.reasoning = row
        .get("reasoning")
        .or_else(|| row.pointer("/capabilities/reasoning"))
        .or_else(|| row.pointer("/capabilities/thinking/supported"))
        .or_else(|| row.get("thinking"))
        .and_then(Value::as_bool)
        .or(model.reasoning)
        .or_else(|| {
            Some(
                [
                    "reasoner",
                    "deepseek-r1",
                    "qwq",
                    "qwen3",
                    "gpt-5",
                    "o1",
                    "o3",
                    "o4",
                    "gemini-2.5",
                    "gemini-3",
                ]
                .into_iter()
                .any(|tag| lower.split('/').any(|part| part.starts_with(tag)))
                    || lower.ends_with("-reasoner"),
            )
        });
    if model.input.is_empty() {
        model.input = vec![ModelInputModality::Text];
        if row.pointer("/capabilities/vision").and_then(Value::as_bool) == Some(true) {
            model.input.push(ModelInputModality::Image);
        }
    }
    match seed.map(AnyModel::model_type) {
        Some(ModelType::Image) => AnyModel::Image(model),
        Some(ModelType::Classifier) => AnyModel::Classifier(model),
        _ => AnyModel::Chat(model),
    }
}

fn positive_integer(row: &Value, fields: &[&str]) -> Option<u64> {
    fields.iter().find_map(|field| {
        row.get(field)
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
    })
}
