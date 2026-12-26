//! Dynamic model lists served by inference providers.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use kiana_ai::auth::types::ModelAuth;
use kiana_ai::models::{ModelsStore, ModelsStoreEntry};
use kiana_ai::types::{AnyModel, Model, ModelType};
use reqwest::StatusCode;
use reqwest::header::{ETAG, HeaderMap, HeaderValue, IF_NONE_MATCH};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use url::Url;

mod identity;
mod inspect;
pub use inspect::{OfferedModel, UpstreamListing, inspect_upstream};
mod metadata;
use identity::discovery_headers;
pub use metadata::CatalogMetadata;

pub(crate) const DEFAULT_PROBE_TIMEOUT_MS: u64 = 15_000;
const MAX_CATALOG_BYTES: usize = 8 * 1024 * 1024;
const MAX_CATALOG_PAGES: usize = 100;
const FETCHED_AT: &str = "fetched_at";
const DECLARED: &str = "declared";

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
    #[serde(skip)]
    pub declared: HashMap<String, CatalogMetadata>,
    #[serde(skip)]
    pub checked_at: i64,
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
    #[error("The model configuration or account changed during discovery")]
    Superseded,
}

pub(in crate::models) struct GatewayCatalog {
    pub provider: String,
    pub api: String,
    api_pinned: bool,
    base_url: Url,
    timeout_ms: u64,
}

impl GatewayCatalog {
    pub fn new(
        provider: &str,
        api: &str,
        api_pinned: bool,
        base_url: &str,
        timeout_ms: Option<u64>,
    ) -> Result<Self, DiscoveryError> {
        let base_url = stream_url(base_url, api)?;
        Ok(Self {
            provider: provider.to_owned(),
            api: api.to_owned(),
            api_pinned,
            base_url,
            timeout_ms: timeout_ms
                .unwrap_or(DEFAULT_PROBE_TIMEOUT_MS)
                .clamp(1, 60_000),
        })
    }

    fn endpoint(&self, auth: &ModelAuth) -> Result<Url, DiscoveryError> {
        match auth.base_url.as_deref() {
            Some(base) if !base.is_empty() => stream_url(base, &self.api),
            _ => Ok(self.base_url.clone()),
        }
    }

    pub async fn restore(
        &self,
        store: &dyn ModelsStore,
        auth: &ModelAuth,
        reason: Option<DiscoveryError>,
    ) -> Result<Option<DiscoveryResult>, DiscoveryError> {
        let entry = store
            .read(&self.store_key(auth)?, Default::default())
            .await
            .map_err(|_| DiscoveryError::Store)?;
        Ok(entry.map(|entry| self.project(entry, reason)))
    }

    pub async fn refresh(
        &self,
        store: &dyn ModelsStore,
        seed: &[AnyModel],
        auth: &ModelAuth,
    ) -> Result<DiscoveryResult, DiscoveryError> {
        let key = self.store_key(auth)?;
        let cached = store
            .read(&key, Default::default())
            .await
            .map_err(|_| DiscoveryError::Store)?;
        let request = self.fetch(seed, auth, cached.as_ref()).await;
        match request {
            Ok(entry) => {
                store
                    .write(&key, entry.clone(), Default::default())
                    .await
                    .map_err(|_| DiscoveryError::Store)?;
                Ok(self.project(entry, None))
            }
            // An explicit denial invalidates this identity's prior listing.
            // Falling back after a timeout or a 503 is still useful offline.
            Err(error @ DiscoveryError::Status(401 | 403)) => {
                if cached.is_some() {
                    store
                        .delete(&key, Default::default())
                        .await
                        .map_err(|_| DiscoveryError::Store)?;
                }
                Err(error)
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
        let Some((rows, etag)) = self.list_rows(auth, cached).await? else {
            let mut entry = cached.cloned().ok_or(DiscoveryError::InvalidCatalog)?;
            entry.checked_at = Some(super::now_ms());
            return Ok(entry);
        };
        let now = super::now_ms();
        let mut declared = HashMap::new();
        let models = catalog_models(&rows, self, seed, auth, &mut declared)?;
        Ok(ModelsStoreEntry {
            models,
            checked_at: Some(now),
            etag,
            extra: [
                (FETCHED_AT.to_owned(), Value::from(now)),
                (DECLARED.to_owned(), serde_json::json!(declared)),
            ]
            .into_iter()
            .collect(),
            ..ModelsStoreEntry::default()
        })
    }

    async fn list_rows(
        &self,
        auth: &ModelAuth,
        cached: Option<&ModelsStoreEntry>,
    ) -> Result<Option<(Vec<Value>, Option<String>)>, DiscoveryError> {
        let mut endpoint = self.endpoint(auth)?;
        {
            let mut path = endpoint
                .path_segments_mut()
                .map_err(|_| DiscoveryError::Endpoint)?;
            path.push("models");
            if self.provider == "openrouter" {
                path.push("user");
            }
        }
        crate::models::runtime::ModelRuntime::ensure_safe_probe_url(&endpoint)
            .await
            .map_err(|_| DiscoveryError::Endpoint)?;
        let client = kiana_core::http_dispatcher::redirect_manual_http_client()
            .map_err(|_| DiscoveryError::Connect)?;
        let headers = discovery_headers(&self.api, auth)?;
        let mut conditional_headers = headers.clone();
        // Re-parse pre-metadata listings on the first online refresh. An old
        // cache entry may have inferred reasoning from the model name.
        if let Some(etag) = cached
            .filter(|entry| entry.extra.contains_key(DECLARED))
            .and_then(|entry| entry.etag.as_deref())
        {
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
        if response.status() == StatusCode::NOT_MODIFIED && cached.is_some() {
            return Ok(None);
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
        // The first page's validator cannot validate subsequent pages.
        Ok(Some((rows, etag.filter(|_| !paginated))))
    }

    fn project(&self, entry: ModelsStoreEntry, offline: Option<DiscoveryError>) -> DiscoveryResult {
        let declared = entry
            .extra
            .get(DECLARED)
            .and_then(|value| HashMap::<String, CatalogMetadata>::deserialize(value).ok())
            .unwrap_or_default();
        let models = entry
            .models
            .into_iter()
            .map(|row| {
                let mut model = row.model().clone();
                if row.model_type() == ModelType::Chat
                    && matches!(self.api.as_str(), "openai-completions" | "openai-responses")
                {
                    if self.api_pinned {
                        model.api.clone_from(&self.api);
                    } else if let Some(api @ ("openai-completions" | "openai-responses")) =
                        declared.get(&model.id).and_then(|d| d.api.as_deref())
                    {
                        model.api = api.to_owned();
                    }
                }
                model.base_url = self.inference_base_url(&model.api);
                match row.model_type() {
                    ModelType::Chat => AnyModel::Chat(model),
                    ModelType::Image => AnyModel::Image(model),
                    ModelType::Classifier => AnyModel::Classifier(model),
                }
            })
            .collect();
        DiscoveryResult {
            models,
            declared,
            checked_at: entry.checked_at.unwrap_or_default(),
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

    fn inference_base_url(&self, api: &str) -> String {
        let base_url = self.base_url.as_str();
        if api == "anthropic-messages" {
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
    declared: &mut HashMap<String, CatalogMetadata>,
) -> Result<Vec<AnyModel>, DiscoveryError> {
    let mut valid_id = false;
    // 按名字+用途选种子：同名的聊天种子优先于分类器/图像种子，避免聊天行被克隆成分类器。
    let (seed_by_id, chat_seed) = crate::models::model_family::catalog_seed_maps(seed);
    let chat_seed_models: Vec<Model> = chat_seed
        .values()
        .map(|entry| entry.model().clone())
        .collect();
    let mut models: Vec<_> = rows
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
            if id.trim().is_empty()
                || id.chars().any(char::is_control)
                || contains_credential(id, auth)
                || declared.contains_key(id)
            {
                return None;
            }
            valid_id = true;
            if row.get("lifecycle").and_then(Value::as_str) == Some("retired")
                || (!seed_by_id.contains_key(id) && metadata::explicitly_non_chat(row))
            {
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
            let mut metadata = CatalogMetadata::parse(row);
            if target.provider == "openrouter"
                && let Some(price) = row.get("pricing").filter(|p| p.is_object())
            {
                metadata.cost = Some(kiana_ai::providers::openrouter_api::open_router_cost(Some(
                    price,
                )));
            }
            let seed_entry = chat_seed
                .get(id)
                .copied()
                .or_else(|| seed_by_id.get(id).copied());
            let mut model = model_from_row(row, id, target, seed_entry, auth, &metadata);
            crate::models::model_family::apply_catalog_family_thinking(
                &target.provider,
                &mut model,
                &chat_seed_models,
            );
            declared.insert(id.to_owned(), metadata);
            Some(model)
        })
        .collect();
    if !rows.is_empty() && !valid_id {
        return Err(DiscoveryError::InvalidCatalog);
    }
    // discovered 会整体替换内置种子；只保留远端同 id 的非聊天种子（如与聊天同名的分类器），
    // 让同名两种用途都能继续用，同时不把远端未列出的非聊天种子塞进账号目录。
    let remote_ids: HashSet<&str> = declared.keys().map(String::as_str).collect();
    crate::models::model_family::append_preserved_non_chat_seeds(
        &mut models,
        seed,
        rows,
        &remote_ids,
        metadata::explicitly_non_chat,
    );
    Ok(models)
}

fn model_from_row(
    row: &Value,
    id: &str,
    target: &GatewayCatalog,
    seed: Option<&AnyModel>,
    auth: &ModelAuth,
    metadata: &CatalogMetadata,
) -> AnyModel {
    let mut model = seed.map_or_else(Model::default, |entry| entry.model().clone());
    model.id = id.to_owned();
    model.provider = target.provider.clone();
    let shared_endpoint = |api: &str| matches!(api, "openai-completions" | "openai-responses");
    let native_messages = target.provider == "openrouter" && model.api == "anthropic-messages";
    if model.api.is_empty()
        || (model.model_type.is_none_or(|kind| kind == ModelType::Chat)
            && !native_messages
            && !(shared_endpoint(&target.api) && shared_endpoint(&model.api)))
    {
        model.api.clone_from(&target.api);
    }
    model.base_url.clear();
    model.headers = None;
    model.name = ["display_name", "displayName", "name"]
        .into_iter()
        .find_map(|field| row.get(field).and_then(Value::as_str))
        .filter(|name| {
            !name.is_empty()
                && !name.chars().any(char::is_control)
                && !name.starts_with("models/")
                && !contains_credential(name, auth)
        })
        .or_else(|| seed.map(|entry| entry.model().name.as_str()))
        .unwrap_or(id)
        .to_owned();
    metadata.apply(&mut model);
    let kind = seed.map(AnyModel::model_type).unwrap_or(ModelType::Chat);
    model.model_type = (kind != ModelType::Chat).then_some(kind);
    match kind {
        ModelType::Image => AnyModel::Image(model),
        ModelType::Classifier => AnyModel::Classifier(model),
        ModelType::Chat => AnyModel::Chat(model),
    }
}
