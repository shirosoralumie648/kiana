//! Loading configuration may look up a local cache identity. Only an
//! explicit online refresh may resolve credentials through the full provider.
use super::{DiscoveryError, ModelRuntime};
use kiana_ai::auth::types::{Credential, CredentialStore, ModelAuth};
use kiana_ai::models::merge_headers;

impl ModelRuntime {
    pub(super) async fn local_catalog_auth(
        &self,
        provider_id: &str,
        stored: bool,
    ) -> Option<ModelAuth> {
        let credential = if stored || self.inner.credentials.has_runtime_api_key(provider_id) {
            Some(
                self.inner
                    .credentials
                    .read(provider_id, Default::default())
                    .await
                    .ok()??,
            )
        } else {
            None
        };
        self.catalog_auth_for_credential(provider_id, credential)
    }

    pub(super) fn catalog_auth_for_credential(
        &self,
        provider_id: &str,
        credential: Option<Credential>,
    ) -> Option<ModelAuth> {
        let stored_key = if let Some(credential) = credential {
            let Credential::ApiKey(key) = credential else {
                return None;
            };
            Some(key.key.filter(|key| !key.is_empty())?)
        } else {
            None
        };
        let env_key = kiana_ai::env_api_keys::get_env_api_key(provider_id, None)
            .filter(|key| key != "<authenticated>");
        let config = self.model_provider_config(provider_id);
        let extension = self.get_registered_provider_config(provider_id);
        let mut auth = crate::models::composer::local_catalog_auth(
            config.as_deref(),
            extension.as_ref(),
            stored_key,
            env_key,
        )?;
        if let Some(provider) = self.get_provider(provider_id) {
            auth.headers = merge_headers(provider.headers().cloned(), auth.headers);
        }
        Some(auth)
    }

    pub(super) async fn gateway_auth(
        &self,
        provider_id: &str,
    ) -> Result<ModelAuth, DiscoveryError> {
        let provider = self
            .get_provider(provider_id)
            .ok_or(DiscoveryError::UnknownProvider)?;
        let resolution = tokio::time::timeout(
            std::time::Duration::from_millis(self.model_probe_timeout_ms(provider_id)),
            self.get_auth_for_provider(provider_id, Default::default()),
        )
        .await
        .map_err(|_| DiscoveryError::Timeout)?;
        let mut auth = resolution
            .map_err(|_| DiscoveryError::Auth)?
            .map_or_else(ModelAuth::default, |result| result.auth);
        auth.headers = merge_headers(provider.headers().cloned(), auth.headers);
        Ok(auth)
    }
}
