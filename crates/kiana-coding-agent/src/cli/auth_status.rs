//! Credential readiness and the stable, secret-free auth status format.

use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::sync::LazyLock;

use kiana_ai::auth::types::{
    AuthError, AuthOperationOptions, AuthType, Credential, CredentialStore,
};
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::CredentialsStoreMode;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::cli::auth_command::get_auth_credential;

pub const ALL_AUTH_ERROR_CODES: [&str; 15] = [
    "keyring_unavailable",
    "keyring_locked",
    "keyring_timeout",
    "keyring_verify_failed",
    "keyring_backend_error",
    "invalid_api_key",
    "unknown_provider",
    "empty_api_key",
    "auth_json_invalid",
    "auth_json_unreadable",
    "tls_ca_read_failed",
    "tls_ca_parse_failed",
    "tls_client_cert_read_failed",
    "tls_client_key_read_failed",
    "tls_client_key_encrypted",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    ApiKey,
    #[serde(rename = "oauth")]
    OAuth,
    None,
}

impl AuthMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "api_key",
            Self::OAuth => "oauth",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EffectiveCredentialStore {
    Keyring,
    File,
    Ephemeral,
}

impl EffectiveCredentialStore {
    fn as_str(self) -> &'static str {
        match self {
            Self::Keyring => "keyring",
            Self::File => "file",
            Self::Ephemeral => "ephemeral",
        }
    }
}

impl From<CredentialsStoreMode> for EffectiveCredentialStore {
    fn from(mode: CredentialsStoreMode) -> Self {
        match mode {
            CredentialsStoreMode::Keyring | CredentialsStoreMode::Auto => Self::Keyring,
            CredentialsStoreMode::File => Self::File,
            CredentialsStoreMode::Ephemeral => Self::Ephemeral,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuthStatusError {
    pub code: &'static str,
    pub message: String,
}

impl AuthStatusError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AuthStatusError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub logged_in: bool,
    pub auth_method: AuthMethod,
    pub api_provider: String,
    pub credential_store: EffectiveCredentialStore,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_type: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AuthStatusError>,
}

impl AuthStatus {
    pub(crate) fn logged_out(provider: &str, store: CredentialsStoreMode) -> Self {
        Self {
            logged_in: false,
            auth_method: AuthMethod::None,
            api_provider: public_status_value(provider, &[]).unwrap_or_else(|| "unknown".into()),
            credential_store: store.into(),
            api_key_source: None,
            email: None,
            org_id: None,
            org_name: None,
            subscription_type: None,
            warnings: Vec::new(),
            error: None,
        }
    }

    pub fn to_json(&self) -> String {
        kiana_json::stringify(&serde_json::to_value(self).expect("AuthStatus is serializable"))
    }
}

pub fn format_auth_status_text(status: &AuthStatus) -> String {
    let mut store = status.credential_store.as_str().to_owned();
    if status.credential_store == EffectiveCredentialStore::Keyring
        && let Some(error) = &status.error
        && matches!(
            error.code,
            "keyring_unavailable" | "keyring_locked" | "keyring_timeout"
        )
    {
        store.push_str(&format!(" (unavailable: {error})"));
    }
    format!(
        "provider: {}\nauth: {}\nstore: {store}",
        status.api_provider,
        status.auth_method.as_str(),
    )
}

pub(crate) async fn check_auth_status(
    status: &mut AuthStatus,
    provider: &str,
    runtime: &ModelRuntime,
    credentials: &dyn CredentialStore,
) -> Result<(), AuthStatusError> {
    let options = AuthOperationOptions::default();
    // Read the store independently so backend errors keep their stable code.
    credentials
        .list(options.clone())
        .await
        .map_err(|error| store_error(&error))?;
    let Some(check) = runtime
        .check_auth(provider, options.clone())
        .await
        .map_err(|error| store_error(&error))?
    else {
        return Ok(());
    };
    let auth = runtime
        .get_auth_for_provider(provider, Default::default())
        .await
        .map_err(|error| store_error(&error))?;
    let Some(auth) = auth else {
        return Ok(());
    };

    let credential = get_auth_credential(Some(&auth));
    if check.r#type == AuthType::OAuth && credential.is_none() {
        return Ok(());
    }

    status.logged_in = true;
    match check.r#type {
        AuthType::ApiKey => {
            status.auth_method = AuthMethod::ApiKey;
            let secrets: Vec<&str> = credential.as_deref().into_iter().collect();
            status.api_key_source = auth
                .source
                .as_deref()
                .or(check.source.as_deref())
                .and_then(|source| public_status_value(source, &secrets));
        }
        AuthType::OAuth => {
            status.auth_method = AuthMethod::OAuth;
            // A refresh can update the account metadata along with the tokens.
            let current = credentials
                .read(provider, options)
                .await
                .map_err(|error| store_error(&error))?;
            if let Some(Credential::OAuth(oauth)) = current {
                let mut secrets = vec![oauth.access.as_str(), oauth.refresh.as_str()];
                secrets.extend(credential.as_deref());
                let account = |key| {
                    oauth
                        .get_str(key)
                        .and_then(|value| public_status_value(value, &secrets))
                };
                status.email = account("email");
                status.org_id = account("orgId");
                status.org_name = account("orgName");
                status.subscription_type = account("subscriptionType");
            }
        }
    }
    Ok(())
}

/// Never return parser diagnostics or backend output that could contain credential data.
pub(crate) fn store_error(error: &AuthError) -> AuthStatusError {
    let (code, message) = match error.error_code.as_deref() {
        Some("keyring_unavailable") => ("keyring_unavailable", "The system keyring is unavailable"),
        Some("keyring_locked") => ("keyring_locked", "The system keyring is locked"),
        Some("keyring_timeout") => ("keyring_timeout", "The system keyring operation timed out"),
        Some("keyring_verify_failed") => ("keyring_verify_failed", "Keyring verification failed"),
        Some("keyring_backend_error") => (
            "keyring_backend_error",
            "The system keyring operation failed",
        ),
        _ => (
            "invalid_api_key",
            "The provider credential could not be resolved",
        ),
    };
    AuthStatusError::new(code, message)
}

pub(crate) fn public_status_value(value: &str, secrets: &[&str]) -> Option<String> {
    static SECRET_PATTERN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)sk-|[a-z0-9_-]{24,}").expect("valid secret pattern")
    });
    (!value.is_empty()
        && !value.chars().any(char::is_control)
        && !SECRET_PATTERN.is_match(value)
        && !secrets
            .iter()
            .any(|secret| !secret.is_empty() && value.contains(secret)))
    .then(|| value.to_owned())
}

pub(crate) fn read_auth_json(path: &Path) -> Result<Option<Map<String, Value>>, AuthStatusError> {
    fn unreadable(error: io::Error) -> AuthStatusError {
        AuthStatusError::new(
            "auth_json_unreadable",
            format!("Cannot read auth.json ({error})"),
        )
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    };
    let metadata = file.metadata().map_err(unreadable)?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(unreadable(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        )));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(unreadable)?;
    if let Ok(text) = std::str::from_utf8(&bytes)
        && let Ok(Value::Object(document)) = kiana_json::parse(text)
    {
        return Ok(Some(document));
    }
    Err(AuthStatusError::new(
        "auth_json_invalid",
        "auth.json must contain a valid JSON object",
    ))
}
