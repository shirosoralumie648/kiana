//! Credential storage for CLI commands, using the active settings and agent directory.

use kiana_ai::auth::types::AuthError;
use kiana_config::auth::keyring::ConfiguredCredentialStore;
use kiana_config::auth::storage::default_auth_path;
use kiana_config::settings::SettingsManager;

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
