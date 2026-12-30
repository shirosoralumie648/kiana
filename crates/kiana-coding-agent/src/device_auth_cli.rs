//! Pair a temporary in-process session or a persistent, revocable executor.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kiana_ai::auth::types::{Credential, CredentialStore, OAuthCredential};
use kiana_config::cloud::CloudError;
use kiana_json::js_string::js_quote;
use serde::Deserialize;
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_util::bytes::Bytes;
use url::Url;

use crate::cli::setup::Output;
use crate::ephemeral::{EphemeralSessionGuard, clear_secret};

mod worker;
pub(crate) use worker::{devices, run};

/// Store slot reserved for the Worker session bearer.
pub const DEVICE_AUTH_PROVIDER: &str = "kiana-device-session";
const START_ROUTE: &str = "/api/auth/device/start";
const POLL_ROUTE: &str = "/api/auth/device/poll";
const BODY_LIMIT: usize = 8 * 1024;

struct DeviceAuthStartRequest;

impl DeviceAuthStartRequest {
    const BODY: &'static [u8] = b"{}";
}

#[derive(Deserialize)]
#[serde(transparent)]
struct SecretString(String);

impl Drop for SecretString {
    fn drop(&mut self) {
        clear_secret(&mut self.0);
    }
}

struct SecretBytes(Vec<u8>);

impl AsRef<[u8]> for SecretBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // SAFETY: these bytes are exclusively owned by this buffer.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

#[derive(Deserialize)]
struct DeviceAuthStartResponse {
    device_code: SecretString,
    user_code: String,
    verification_uri: Option<String>,
    verification_uri_complete: Option<String>,
    expires_in: u64,
    interval: u64,
}

#[derive(Deserialize)]
struct DeviceAuthGrant {
    access_token: SecretString,
    token_type: String,
    session_id: String,
    account_id: Option<String>,
    expires_in: u64,
}

enum DeviceAuthPollResponse {
    Granted(DeviceAuthGrant),
    RetryAfter(u64),
}

/// A bounded exchange's status and body. Response bytes are cleared on drop.
pub struct DeviceAuthResponse {
    status: u16,
    retry_after: Option<u64>,
    body: SecretBytes,
}

impl DeviceAuthResponse {
    /// Build a reply from Worker HTTP status, Retry-After seconds, and JSON bytes.
    pub fn new(status: u16, retry_after: Option<u64>, body: Vec<u8>) -> Self {
        Self {
            status,
            retry_after,
            body: SecretBytes(body),
        }
    }

    fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, CloudError> {
        if self.body.0.len() > BODY_LIMIT {
            return Err(CloudError::ResponseTooLarge { limit: BODY_LIMIT });
        }
        serde_json::from_slice(self.body.as_ref()).map_err(CloudError::InvalidResponse)
    }

    fn poll(&self) -> Result<DeviceAuthPollResponse, CloudError> {
        match self.status {
            200 => self.json().map(DeviceAuthPollResponse::Granted),
            202 => Ok(DeviceAuthPollResponse::RetryAfter(0)),
            429 => Ok(DeviceAuthPollResponse::RetryAfter(
                self.retry_after.unwrap_or(0),
            )),
            410 => Err(CloudError::SessionExpired),
            _ => Err(status_error(self.status)),
        }
    }
}

fn status_error(status: u16) -> CloudError {
    match status {
        401 => CloudError::SessionExpired,
        403 => CloudError::Forbidden,
        429 => CloudError::RateLimited,
        500..=599 => CloudError::Server { status },
        _ => CloudError::HttpStatus { status },
    }
}

fn opaque_code(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn poll_body(code: &str) -> Bytes {
    let quote = SecretString(js_quote(code));
    let mut body = Vec::with_capacity(16 + quote.0.len());
    body.extend_from_slice(b"{\"device_code\":");
    body.extend_from_slice(quote.0.as_bytes());
    body.push(b'}');
    Bytes::from_owner(SecretBytes(body))
}

async fn install(mut grant: DeviceAuthGrant, output: &Output) -> Result<(), CloudError> {
    let token_matches = grant
        .access_token
        .0
        .strip_prefix("kds1.")
        .and_then(|token| token.split_once('.'))
        .is_some_and(|(id, secret)| id == grant.session_id && opaque_code(secret));
    let uuid_matches = grant.session_id.len() == 36
        && grant.session_id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        });
    if !token_matches
        || !uuid_matches
        || grant.token_type != "Bearer"
        || !(1..=3600).contains(&grant.expires_in)
    {
        return Err(CloudError::InvalidDeviceAuthResponse);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CloudError::Message("System clock unavailable".into()))?;
    let expires = (now.as_secs_f64() + grant.expires_in as f64) * 1000.0;
    let token = std::mem::take(&mut grant.access_token.0);
    EphemeralSessionGuard::store_credential(
        DEVICE_AUTH_PROVIDER,
        Credential::OAuth(OAuthCredential::new(token, "", expires)),
    )
    .await
    .map_err(|_| CloudError::Message("Temporary credential store unavailable".into()))?;
    output.write_line_stdout(
        &crate::cloud_error::locale_from_env()
            .format("device.temporary_authorized", &[("id", &grant.session_id)]),
    );
    Ok(())
}

/// Pair a temporary device and run a consumer within its process-local credential scope.
///
/// The transport receives an absolute API path and JSON request bytes. The guard clears the
/// credential store when the consumer returns or the operation is cancelled.
pub async fn with_device_session<T>(
    output: &Output,
    post: impl AsyncFn(&str, Bytes) -> Result<DeviceAuthResponse, CloudError>,
    consume: impl AsyncFnOnce(Arc<dyn CredentialStore>) -> T,
) -> Result<T, CloudError> {
    EphemeralSessionGuard::default()
        .run(async {
            let grant = pair(
                output,
                post,
                Bytes::from_static(DeviceAuthStartRequest::BODY),
                None,
            )
            .await?;
            install(grant, output).await?;
            let store = EphemeralSessionGuard::active_store().ok_or_else(|| {
                CloudError::Message("Temporary credential store unavailable".into())
            })?;
            Ok(consume(store).await)
        })
        .await
}

async fn pair(
    output: &Output,
    post: impl AsyncFn(&str, Bytes) -> Result<DeviceAuthResponse, CloudError>,
    body: Bytes,
    origin: Option<&str>,
) -> Result<DeviceAuthGrant, CloudError> {
    let reply = post(START_ROUTE, body).await?;
    if reply.status != 200 {
        return Err(status_error(reply.status));
    }
    let start: DeviceAuthStartResponse = reply.json()?;
    drop(reply);
    if !opaque_code(&start.device_code.0)
        || !(1..=180).contains(&start.expires_in)
        || !(1..=30).contains(&start.interval)
        || !start
            .user_code
            .strip_prefix("KIAN-")
            .is_some_and(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(CloudError::InvalidDeviceAuthResponse);
    }
    let locale = crate::cloud_error::locale_from_env();
    output.write_line_stdout(&locale.format("device.pairing_code", &[("code", &start.user_code)]));
    if let Some(base) = origin {
        // Derive the browser URL from the configured issuer. Do not send the
        // polling secret to the browser or accept an alternate issuer here.
        let url = format!("{base}/pair?user_code={}", start.user_code);
        output.write_line_stdout(&locale.format("device.confirm", &[("url", &url)]));
    } else if let Some(mut uri) = start
        .verification_uri_complete
        .as_deref()
        .or(start.verification_uri.as_deref())
        .and_then(|value| Url::parse(value).ok())
        .filter(|uri| {
            uri.scheme() == "https"
                && uri.username().is_empty()
                && uri.password().is_none()
                && !uri.as_str().contains(&start.device_code.0)
        })
    {
        if start.verification_uri_complete.is_none() {
            uri.query_pairs_mut()
                .append_pair("user_code", &start.user_code);
        }
        output.write_line_stdout(
            &locale.format("device.confirm_temporary", &[("url", uri.as_str())]),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(start.expires_in);
    let body = poll_body(&start.device_code.0);
    let mut delay = start.interval;
    loop {
        let now = Instant::now();
        let wait = Duration::from_secs(delay);
        if wait >= deadline.saturating_duration_since(now) {
            sleep_until(deadline).await;
            return Err(CloudError::SessionExpired);
        }
        sleep_until(now + wait).await;
        let reply = timeout_at(deadline, post(POLL_ROUTE, body.clone()))
            .await
            .map_err(|_| CloudError::SessionExpired)??;
        match reply.poll()? {
            DeviceAuthPollResponse::Granted(grant) => return Ok(grant),
            DeviceAuthPollResponse::RetryAfter(seconds) => {
                delay = (delay.saturating_mul(2)).min(30).max(seconds)
            }
        }
    }
}
