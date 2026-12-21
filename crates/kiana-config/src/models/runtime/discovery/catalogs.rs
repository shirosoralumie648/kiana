//! Account-specific listings are kept apart from provider seed data. Refreshing a
//! provider publishes its models and evidence together, even when the list is empty.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures::{StreamExt, stream};
use kiana_ai::auth::types::{AuthOperationOptions, CredentialStore};
use kiana_ai::models::ModelsStore;
use kiana_ai::types::AnyModel;
use kiana_ai::utils::abort::AbortScope;
use serde::Serialize;

use super::super::{Arc, IndexMap, ModelRuntime, Mutex, lock};
use crate::models::public_catalog::{Overlay, PublicCatalog};
use crate::models::remote_catalog::{
    CatalogMetadata, DiscoveryError, DiscoveryResult, ModelCatalogSource,
};
use crate::resolve_config_value::is_command_config_value;

const RECHECK: Duration = Duration::from_secs(300);
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayModelInfo {
    pub cached: bool,
    pub fetched_at: i64,
    pub checked_at: i64,
    pub declared: Option<CatalogMetadata>,
}

#[derive(Debug, Clone)]
pub struct CatalogRefresh {
    pub provider: String,
    pub count: usize,
    pub cached: bool,
    pub warning: Option<String>,
}

struct Listing {
    models: Arc<[AnyModel]>,
    declared: HashMap<String, CatalogMetadata>,
    cached: bool,
    checked_at: i64,
    fetched_at: i64,
}

impl Listing {
    fn from_result(result: &DiscoveryResult, cached: bool) -> Self {
        Self {
            models: Arc::from(result.models.clone()),
            declared: result.declared.clone(),
            cached,
            checked_at: result.checked_at,
            fetched_at: result.fetched_at,
        }
    }
}

pub(in crate::models::runtime) struct GatewayCatalogs {
    pub(in crate::models::runtime) store: Arc<dyn ModelsStore>,
    central_openrouter: bool,
    pub(super) catalog: PublicCatalog,
    listings: Mutex<IndexMap<String, Listing>>,
    retry_at: Mutex<HashMap<String, Instant>>,
    pub(super) observations: super::observations::Observations,
    // Never hold the publication lock during HTTP. Switching accounts can
    // invalidate an old response without waiting for the server.
    pub(super) revisions: tokio::sync::Mutex<HashMap<String, u64>>,
    requests: tokio::sync::Mutex<()>,
}

impl GatewayCatalogs {
    pub fn new(
        store: Arc<dyn ModelsStore>,
        central_openrouter: bool,
        catalog: PublicCatalog,
    ) -> Self {
        Self {
            store,
            central_openrouter,
            catalog,
            listings: Mutex::default(),
            retry_at: Mutex::default(),
            observations: Default::default(),
            revisions: Default::default(),
            requests: Default::default(),
        }
    }

    pub fn supplement(&self, provider_id: &str) -> Option<Overlay> {
        if matches!(provider_id, "kiana" | "radius") {
            return None;
        }
        let listings = lock(&self.listings);
        self.catalog
            .overlay(listings.get(provider_id).map(|l| &l.declared))
    }

    pub fn models(&self, provider_id: &str) -> Option<Arc<[AnyModel]>> {
        lock(&self.listings)
            .get(provider_id)
            .map(|entry| entry.models.clone())
    }

    pub(super) fn replace_cached(
        &self,
        all: bool,
        results: impl Iterator<Item = (String, Option<DiscoveryResult>)>,
    ) {
        let mut listings = lock(&self.listings);
        let mut retry_at = lock(&self.retry_at);
        if all {
            listings.clear();
            retry_at.clear();
            self.observations.clear(None);
        }
        for (id, result) in results {
            if !all {
                self.observations.clear(Some(&id));
            }
            retry_at.remove(&id);
            if let Some(result) = result {
                listings.insert(id, Listing::from_result(&result, true));
            } else {
                listings.shift_remove(&id);
            }
        }
    }
}

impl ModelRuntime {
    pub fn has_account_catalog(&self, provider_id: &str) -> bool {
        lock(&self.inner.gateway_catalogs.listings).contains_key(provider_id)
    }

    /// Skip the startup round trip only for accounts whose own listing was
    /// recently verified. A timestamp in the future cannot extend this window.
    /// Opening the picker may still revalidate a restored listing in the background.
    pub fn providers_without_recent_catalog(&self) -> Vec<String> {
        let mut ids = self.provider_ids();
        let now = super::super::now_ms();
        let entries = lock(&self.inner.gateway_catalogs.listings);
        ids.retain(|id| {
            !entries.get(id).is_some_and(|entry| {
                entry.checked_at > 0
                    && entry.checked_at <= now
                    && Duration::from_millis((now - entry.checked_at) as u64) < RECHECK
            })
        });
        ids
    }

    /// A model may have both a user override and a provider declaration.
    pub fn gateway_model_info(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Option<GatewayModelInfo> {
        let entries = lock(&self.inner.gateway_catalogs.listings);
        let entry = entries.get(provider_id)?;
        if !entry.declared.contains_key(model_id)
            && !entry.models.iter().any(|m| m.model().id == model_id)
        {
            return None;
        }
        Some(GatewayModelInfo {
            cached: entry.cached,
            fetched_at: entry.fetched_at,
            checked_at: entry.checked_at,
            declared: entry.declared.get(model_id).cloned(),
        })
    }

    pub fn model_catalog_source(&self, provider_id: &str, model_id: &str) -> ModelCatalogSource {
        if provider_id == crate::cloud::CLOUD_PROVIDER
            && self
                .get_model(provider_id, model_id)
                .as_ref()
                .is_some_and(crate::cloud::is_hosted_model)
        {
            return ModelCatalogSource::Discovered;
        }
        if let Some(source) =
            lock(&self.inner.config).configured_model_source(provider_id, model_id)
        {
            return source;
        }
        if self.gateway_model_info(provider_id, model_id).is_some() {
            ModelCatalogSource::Discovered
        } else {
            ModelCatalogSource::Seed
        }
    }

    /// Credential writes already committed. Only publish a matching local
    /// listing, never the old tenant's models, retries or observations.
    pub(in crate::models::runtime) async fn restore_credential_catalog(
        &self,
        id: &str,
        signal: &AbortScope,
    ) {
        let state = &self.inner.gateway_catalogs;
        let mut revisions = state.revisions.lock().await;
        *revisions.entry(id.to_owned()).or_default() += 1;
        let restore = async {
            let target = self
                .gateway_target(id, self.gateway_base(id).as_deref())
                .ok()?;
            let credential = self
                .inner
                .credentials
                .read(
                    id,
                    AuthOperationOptions {
                        signal: Some(signal.clone()),
                    },
                )
                .await
                .ok()?;
            let auth = self.catalog_auth_for_credential(id, credential)?;
            target
                .restore(state.store.as_ref(), &auth, None)
                .await
                .ok()
                .flatten()
        };
        let cancel = signal.token();
        let cached = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            result = restore => result,
        };
        state.replace_cached(false, std::iter::once((id.to_owned(), cached)));
        self.recompose_provider(id);
        self.update_model_snapshot();
    }

    /// A provider refresh with a central catalog already queried OpenRouter's
    /// account endpoint via its personalized catalog wrapper.
    pub(in crate::models::runtime) async fn discover_after_refresh(
        &self,
        providers: Option<&[String]>,
        force: bool,
    ) {
        let mut ids = providers.map_or_else(|| self.provider_ids(), <[String]>::to_vec);
        if self.inner.gateway_catalogs.central_openrouter {
            ids.retain(|id| id != "openrouter");
        }
        self.discover_configured_models(Some(&ids), force).await;
    }

    /// Force one discovery, as requested by a user or IDE.
    pub async fn discover_models(
        &self,
        provider_id: &str,
    ) -> Result<DiscoveryResult, DiscoveryError> {
        let _requests = self.inner.gateway_catalogs.requests.lock().await;
        let (result, ()) = tokio::join!(
            self.discover_locked(provider_id),
            self.refresh_public_metadata(false)
        );
        result
    }

    async fn fetch_listing(&self, provider_id: &str) -> Result<DiscoveryResult, DiscoveryError> {
        let state = &self.inner.gateway_catalogs;
        let base = self.gateway_base(provider_id);
        let target = self.gateway_target(provider_id, base.as_deref())?;
        let seed = base
            .as_ref()
            .map(|provider| provider.get_all_models())
            .unwrap_or_default();
        let auth = if self.model_probes_online() {
            self.gateway_auth(provider_id).await
        } else {
            Err(DiscoveryError::Offline)
        };
        match auth {
            Ok(auth) => target.refresh(state.store.as_ref(), &seed, &auth).await,
            Err(DiscoveryError::Offline) => match self
                .local_catalog_auth(
                    provider_id,
                    self.list_credentials(Default::default())
                        .await
                        .map_err(|_| DiscoveryError::Auth)?
                        .iter()
                        .any(|entry| entry.provider_id == provider_id),
                )
                .await
            {
                Some(auth) => target
                    .restore(state.store.as_ref(), &auth, Some(DiscoveryError::Offline))
                    .await
                    .and_then(|entry| entry.ok_or(DiscoveryError::Offline)),
                None => Err(DiscoveryError::Offline),
            },
            Err(error) => Err(error),
        }
    }

    async fn discover_locked(&self, id: &str) -> Result<DiscoveryResult, DiscoveryError> {
        let state = &self.inner.gateway_catalogs;
        let revision = *state
            .revisions
            .lock()
            .await
            .entry(id.to_owned())
            .or_default();
        let result = self.fetch_listing(id).await;
        let revisions = state.revisions.lock().await;
        if revisions.get(id) != Some(&revision) {
            return Err(DiscoveryError::Superseded);
        }
        let delay = if result.as_ref().is_ok_and(|r| !r.offline) {
            RECHECK
        } else {
            RETRY
        };
        lock(&state.retry_at).insert(id.to_owned(), Instant::now() + delay);
        let changed = match &result {
            Ok(data) => {
                lock(&state.listings)
                    .insert(id.to_owned(), Listing::from_result(data, data.offline));
                true
            }
            Err(DiscoveryError::Status(401 | 403)) => {
                state.observations.clear(Some(id));
                // A rejected credential must not make all of the seed models reappear.
                lock(&state.listings).insert(
                    id.to_owned(),
                    Listing {
                        models: Arc::from([]),
                        declared: HashMap::new(),
                        cached: false,
                        checked_at: 0,
                        fetched_at: 0,
                    },
                );
                true
            }
            Err(_) => lock(&state.listings).shift_remove(id).is_some(),
        };
        if changed {
            self.recompose_provider(id);
            self.update_model_snapshot();
        }
        result
    }

    fn auto_discovery_enabled(&self, id: &str) -> bool {
        if !self.has_configured_auth(id) || self.is_using_oauth(id) {
            return false;
        }
        let config = self.model_provider_config(id);
        if let Some(config) = &config
            && (config.discover_models == Some(false)
                || config
                    .api_key
                    .as_deref()
                    .is_some_and(is_command_config_value)
                || config
                    .headers
                    .iter()
                    .flat_map(|h| h.values())
                    .any(|h| is_command_config_value(h)))
        {
            return false;
        }
        // Extensions manage their own refresh and credential lifetimes.
        if self.get_registered_provider_config(id).is_some()
            || self.get_registered_native_provider(id).is_some()
        {
            return false;
        }
        let Ok(target) = self.gateway_target(id, self.gateway_base(id).as_deref()) else {
            return false;
        };
        matches!(
            target.api.as_str(),
            "openai-completions"
                | "openai-responses"
                | "anthropic-messages"
                | "google-generative-ai"
        )
    }

    /// Refresh eligible gateways without starting generation, preflight or OAuth login.
    /// The cooldown avoids an HTTP round trip on every picker open.
    pub async fn discover_configured_models(
        &self,
        providers: Option<&[String]>,
        force: bool,
    ) -> Vec<CatalogRefresh> {
        if !self.model_probes_online() {
            return Vec::new();
        }
        let state = &self.inner.gateway_catalogs;
        let _requests = state.requests.lock().await;
        let (results, ()) = tokio::join!(
            self.discover_accounts(providers, force),
            self.refresh_public_metadata(force)
        );
        results
    }

    async fn refresh_public_metadata(&self, force: bool) {
        if self.model_probes_online() && self.inner.gateway_catalogs.catalog.refresh(force).await {
            // Publish the overlay even when no account catalog was due.
            for id in self.provider_ids() {
                self.recompose_provider(&id);
            }
            self.update_model_snapshot();
        }
    }

    async fn discover_accounts(
        &self,
        providers: Option<&[String]>,
        force: bool,
    ) -> Vec<CatalogRefresh> {
        let state = &self.inner.gateway_catalogs;
        let mut ids = providers.map_or_else(|| self.provider_ids(), <[String]>::to_vec);
        // Kiana uses its public metadata route, never an account /models
        // probe carrying provider credentials.
        let hosted = ids.iter().any(|id| id == crate::cloud::CLOUD_PROVIDER)
            && lock(&self.inner.builtins).contains_key(crate::cloud::CLOUD_PROVIDER);
        if hosted {
            ids.retain(|id| id != crate::cloud::CLOUD_PROVIDER);
        }
        ids.retain(|id| {
            (force
                || lock(&state.retry_at)
                    .get(id)
                    .is_none_or(|t| *t <= Instant::now()))
                && self.auto_discovery_enabled(id)
        });
        let regular = stream::iter(ids)
            .map(|provider| async move {
                let (count, cached, warning) = match self.discover_locked(&provider).await {
                    Ok(data) => (
                        data.models.len(),
                        data.offline,
                        data.warnings.into_iter().next(),
                    ),
                    Err(error) => (0, false, Some(error.to_string())),
                };
                CatalogRefresh {
                    provider,
                    count,
                    cached,
                    warning,
                }
            })
            .buffered(4)
            .collect::<Vec<_>>();
        let cloud = async {
            if hosted {
                Some(self.refresh_hosted(force).await)
            } else {
                None
            }
        };
        let (mut reports, hosted) = tokio::join!(regular, cloud);
        reports.extend(hosted);
        reports
    }

    async fn refresh_hosted(&self, force: bool) -> CatalogRefresh {
        let id = crate::cloud::CLOUD_PROVIDER;
        let result = self
            .inner
            .models
            .refresh(kiana_ai::models::ModelsRefreshOptions {
                providers: Some(vec![id.to_owned()]),
                allow_network: Some(true),
                force: Some(force),
                ..Default::default()
            })
            .await;
        self.update_model_snapshot();
        let auth = self
            .refresh_provider_availability(id, &AbortScope::new())
            .await;
        let failed = result.as_ref().is_err()
            || result.is_ok_and(|r| r.errors.contains_key(id))
            || auth.is_err();
        let count = self
            .get_available_snapshot()
            .iter()
            .filter(|m| m.provider == id)
            .count();
        CatalogRefresh {
            provider: id.to_owned(),
            count,
            cached: failed && count > 0,
            warning: failed.then(|| "无法更新 Kiana 云端目录，请检查账号和连接。".into()),
        }
    }
}
