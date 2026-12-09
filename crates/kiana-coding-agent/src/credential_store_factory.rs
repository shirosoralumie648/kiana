//! Credential storage for CLI commands, using the active settings and agent directory.

use std::sync::Arc;

use kiana_ai::auth::types::{AuthError, CredentialStore};
use kiana_config::auth::keyring::ConfiguredCredentialStore;
use kiana_config::auth::storage::default_auth_path;
use kiana_config::settings::{CredentialsStoreMode, SettingsManager};

use crate::ephemeral::EphemeralSessionGuard;

/// Build the configured store, including the effective mode and backend warnings.
pub async fn build_credential_store(
    settings: &SettingsManager,
    no_refresh: bool,
) -> Result<ConfiguredCredentialStore, AuthError> {
    ConfiguredCredentialStore::new(
        &default_auth_path(),
        settings.get_credentials_store(),
        no_refresh,
        None,
        None,
    )
    .await
}

pub(crate) enum InvocationCredentialStore {
    Configured(ConfiguredCredentialStore),
    Temporary(Arc<dyn CredentialStore>),
}

impl InvocationCredentialStore {
    pub(crate) async fn open(
        settings: &SettingsManager,
        no_refresh: bool,
    ) -> Result<Self, AuthError> {
        match EphemeralSessionGuard::active_store() {
            Some(store) => Ok(Self::Temporary(store)),
            None => build_credential_store(settings, no_refresh)
                .await
                .map(Self::Configured),
        }
    }

    pub(crate) fn store(&self) -> Arc<dyn CredentialStore> {
        match self {
            Self::Configured(configured) => configured.store(),
            Self::Temporary(store) => Arc::clone(store),
        }
    }

    pub(crate) fn effective_store(&self) -> CredentialsStoreMode {
        match self {
            Self::Configured(configured) => configured.effective_store(),
            Self::Temporary(_) => CredentialsStoreMode::Ephemeral,
        }
    }

    pub(crate) fn warnings(&self) -> Vec<String> {
        match self {
            Self::Configured(configured) => configured.warnings(),
            Self::Temporary(_) => Vec::new(),
        }
    }
}
