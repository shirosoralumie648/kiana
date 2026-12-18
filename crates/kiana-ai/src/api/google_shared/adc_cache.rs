//! 按凭据来源复用 Google 默认凭据的访问令牌，到期前重新获取，避免不同来源共用缓存结果。

use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Weak};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::{
    GoogleClientConfig, GoogleFailure, adc_credentials_access_token, gcp_residency,
    google_metadata_access_token, metadata_base_url, ping_google_metadata,
};
use crate::env_api_keys::default_adc_path;
use crate::http::reqwest_client::ABORTED_MESSAGE;
use crate::http::{ExpiringTokenCache, HttpClient};
use crate::types::StreamOptions;
use crate::utils::provider_env::get_provider_env_value;

const NO_ADC_FOUND: &str = "Could not load the default credentials. Browse to https://cloud.google.com/docs/authentication/getting-started for more information.";

type AdcTokenCache = ExpiringTokenCache<(TokenSource, Option<FetchSource>), String>;
static TOKEN_CACHE: LazyLock<AdcTokenCache> =
    LazyLock::new(|| ExpiringTokenCache::new(Duration::from_secs(120)));

pub(super) type AccessToken = (String, Option<Duration>);

#[derive(PartialEq, Eq, Hash)]
enum TokenSource {
    File {
        path: PathBuf,
        working_dir: PathBuf,
        modified: SystemTime,
        created: Option<SystemTime>,
        size: u64,
    },
    Metadata {
        base: String,
        probe: bool,
    },
}

// An injected transport may use a separate identity. Store a weak reference so
// cache entries reserve its pointer without extending the client's lifetime.
struct FetchSource(Weak<dyn HttpClient>);

impl PartialEq for FetchSource {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Eq for FetchSource {}

impl Hash for FetchSource {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.as_ptr().cast::<()>().hash(state);
    }
}

/// Prefer explicitly configured ADC files, then the well-known local file, then GCE metadata.
pub(super) async fn vertex_access_token(
    client: &GoogleClientConfig,
    options: &StreamOptions,
) -> Result<String, GoogleFailure> {
    let env = options.env.as_ref();
    if !crate::utils::provider_env::allows_process_env(env) {
        return Err(GoogleFailure::new(NO_ADC_FOUND));
    }
    let key_filename = client
        .google_auth_key_filename
        .clone()
        .or_else(|| get_provider_env_value("GOOGLE_APPLICATION_CREDENTIALS", env))
        .or_else(|| get_provider_env_value("google_application_credentials", env));
    if let Some(path) = key_filename {
        return file_access_token(Path::new(&path), true, options).await;
    }
    if let Some(path) = default_adc_path(env).filter(|path| path.is_file()) {
        return file_access_token(&path, false, options).await;
    }
    metadata_access_token(options).await
}

async fn file_access_token(
    path: &Path,
    explicit: bool,
    options: &StreamOptions,
) -> Result<String, GoogleFailure> {
    let read_error = |error: std::io::Error| {
        GoogleFailure::new(format!(
            "The file at {} does not exist, or it is not a file. {error}",
            path.display()
        ))
    };
    let credential_error = |error: GoogleFailure| {
        if explicit {
            GoogleFailure::new(format!(
                "Unable to read the credential file specified by the GOOGLE_APPLICATION_CREDENTIALS environment variable: {}",
                error.message
            ))
        } else {
            error
        }
    };
    let mut file = File::open(path).map_err(|error| credential_error(read_error(error)))?;
    let source = file_source(path, &file);
    cached_access_token(source, options, async {
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|error| credential_error(read_error(error)))?;
        let credentials = serde_json::from_str(&text).map_err(|error| {
            credential_error(GoogleFailure::new(format!(
                "Invalid JSON key file: {error}"
            )))
        })?;
        adc_credentials_access_token(&credentials, options).await
    })
    .await
}

fn file_source(path: &Path, file: &File) -> Option<TokenSource> {
    let metadata = file.metadata().ok()?;
    let working_dir = std::env::current_dir().ok()?;
    Some(TokenSource::File {
        path: working_dir.join(path),
        // External account sources may refer to a file relative to this directory.
        working_dir,
        modified: metadata.modified().ok()?,
        created: metadata.created().ok(),
        size: metadata.len(),
    })
}

async fn metadata_access_token(options: &StreamOptions) -> Result<String, GoogleFailure> {
    let env = options.env.as_ref();
    let detection = get_provider_env_value("METADATA_SERVER_DETECTION", env);
    let probe = match detection
        .as_deref()
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("assume-present") => false,
        Some("bios-only") if gcp_residency(env) => false,
        Some("bios-only" | "none") => return Err(GoogleFailure::new(NO_ADC_FOUND)),
        Some("ping-only") | None => true,
        Some(other) => {
            return Err(GoogleFailure::new(format!(
                "Unknown `METADATA_SERVER_DETECTION` env variable. Got `{other}`, but it should be `assume-present`, `none`, `bios-only`, `ping-only`, or unset"
            )));
        }
    };
    let base = metadata_base_url(env);
    let source = TokenSource::Metadata {
        base: base.clone(),
        probe,
    };
    cached_access_token(Some(source), options, async {
        if probe && !ping_google_metadata(&base, options).await {
            return Err(GoogleFailure::new(NO_ADC_FOUND));
        }
        google_metadata_access_token(&base, options).await
    })
    .await
}

async fn cached_access_token(
    source: Option<TokenSource>,
    options: &StreamOptions,
    refresh: impl Future<Output = Result<AccessToken, GoogleFailure>>,
) -> Result<String, GoogleFailure> {
    let token = async {
        if let Some(source) = source {
            let transport = options
                .fetch
                .as_ref()
                .map(|fetch| FetchSource(Arc::downgrade(fetch)));
            TOKEN_CACHE
                .get_or_try_refresh((source, transport), refresh)
                .await
        } else {
            refresh.await.map(|(token, _)| token)
        }
    };
    if let Some(signal) = options.signal.as_ref() {
        tokio::select! {
            biased;
            _ = signal.cancelled() => Err(GoogleFailure::new(ABORTED_MESSAGE)),
            result = token => result,
        }
    } else {
        token.await
    }
}

pub(super) fn relative_token_lifetime(response: &Value) -> Option<Duration> {
    let expires_in = response.get("expires_in")?;
    let seconds = expires_in
        .as_u64()
        .or_else(|| expires_in.as_str()?.parse().ok())?;
    Some(Duration::from_secs(seconds))
}

pub(super) fn impersonated_token_lifetime(response: &Value) -> Option<Duration> {
    let expiration =
        chrono::DateTime::parse_from_rfc3339(response.get("expireTime")?.as_str()?).ok()?;
    expiration
        .signed_duration_since(chrono::Utc::now())
        .to_std()
        .ok()
}
