//! Device enrollment is separate from provider credentials, profile sync,
//! and the temporary login store. Only the bound Worker receives its bearer.
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kiana_core::config::{get_agent_dir, get_api_base_url, is_offline_mode_enabled};
use kiana_protocol::mesh_sync::relay::MeshCapability;
use reqwest::{Client, Method, RequestBuilder};
use serde::Deserialize;
use serde_json::{Value, json};
use url::{Host, Url};
use zeroize::{Zeroize, Zeroizing};

use crate::atomic_file::{AtomicWriteMode, write_atomic};

pub mod error;
pub mod pm;

pub use error::CloudError;

const MAX_BYTES: u64 = 8192;

pub const RELAY_ROUTE: &str = "/api/mesh/relay";
pub const CLOUD_PROVIDER: &str = "kiana";

/// Resolve the account service only when explicitly connecting. Unconfigured
/// builds do not inherit an unverified public host as a credential recipient.
pub fn cloud_origin() -> Result<Option<String>, CloudError> {
    resolve_origin(
        get_api_base_url().as_deref(),
        load_saved_origin(),
        option_env!("KIANA_DEFAULT_CLOUD_ORIGIN"),
        option_env!("KIANA_CLOUD_ORIGIN"),
    )
}

// Explicit runtime configuration wins. An invalid destination must never
// silently fall through to a different issuer. The origin saved by
// `kiana cloud deploy` sits between the runtime override and the build-time
// defaults. Retain the old build flag for distributions that already package
// a self-hosted Kiana service.
fn resolve_origin(
    runtime: Option<&str>,
    saved: Result<Option<String>, CloudError>,
    packaged: Option<&str>,
    legacy: Option<&str>,
) -> Result<Option<String>, CloudError> {
    if let Some(runtime) = runtime {
        return Ok(Some(validate_origin(runtime)?));
    }
    if let Some(saved) = saved? {
        return Ok(Some(validate_origin(&saved)?));
    }
    packaged
        .filter(|s| !s.is_empty())
        .or_else(|| legacy.filter(|s| !s.is_empty()))
        .map(validate_origin)
        .transpose()
}

fn saved_origin_path() -> PathBuf {
    get_agent_dir().join("cloud-origin")
}

/// 保存自托管账号服务地址，供之后的 `kiana login` 和 `kiana devices` 使用。
pub fn save_origin(origin: &str) -> Result<(), CloudError> {
    save_origin_to(&saved_origin_path(), origin)
}

fn save_origin_to(path: &Path, origin: &str) -> Result<(), CloudError> {
    let origin = validate_origin(origin)?;
    let parent = path.parent().ok_or(CloudError::InvalidPath)?;
    fs::create_dir_all(parent).map_err(|source| CloudError::Io {
        context: "origin_create_dir",
        path: parent.display().to_string(),
        source,
    })?;
    write_atomic(
        path,
        format!("{origin}\n").as_bytes(),
        AtomicWriteMode::Private,
    )
    .map_err(|source| CloudError::Io {
        context: "origin_write",
        path: path.display().to_string(),
        source,
    })
}

fn load_saved_origin() -> Result<Option<String>, CloudError> {
    load_saved_origin_from(&saved_origin_path())
}

// 文件不存在表示没有保存过地址；文件存在但读不了或内容不合法时必须报错，
// 绝不能静默回落到编译期的默认地址。
fn load_saved_origin_from(path: &Path) -> Result<Option<String>, CloudError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        return Err(CloudError::InvalidSavedOrigin { reason: "file" });
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(CloudError::Io {
                context: "origin_read",
                path: path.display().to_string(),
                source,
            });
        }
    };
    let meta = file.metadata().map_err(|source| CloudError::Io {
        context: "origin_read",
        path: path.display().to_string(),
        source,
    })?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(CloudError::InvalidSavedOrigin { reason: "file" });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(CloudError::InvalidSavedOrigin {
                reason: "permissions",
            });
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| CloudError::Io {
            context: "origin_read",
            path: path.display().to_string(),
            source,
        })?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(CloudError::InvalidSavedOrigin { reason: "file" });
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| CloudError::InvalidSavedOrigin { reason: "encoding" })?;
    validate_origin(text.trim_end_matches(['\r', '\n']))
        .map(Some)
        .map_err(saved_origin_error)
}

// 保存的地址来自本机文件，不是 KIANA_API_BASE_URL；报错时点明来源，避免误导。
fn saved_origin_error(error: CloudError) -> CloudError {
    match error {
        CloudError::InvalidOrigin => CloudError::InvalidSavedOrigin { reason: "content" },
        CloudError::InvalidApiBaseUrl => CloudError::InvalidSavedOrigin { reason: "format" },
        other => other,
    }
}

/// Only origins are allowed. In particular, a persisted account cannot be
/// redirected with a path prefix, URL credentials, or a new profile setting.
pub fn validate_origin(raw: &str) -> Result<String, CloudError> {
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) || raw.contains('\\') {
        return Err(CloudError::InvalidOrigin);
    }
    let uri = Url::parse(raw).map_err(|_| CloudError::InvalidApiBaseUrl)?;
    let local = match uri.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if !(uri.scheme() == "https" || (uri.scheme() == "http" && local))
        || !uri.has_host()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.path() != "/"
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return Err(CloudError::InvalidOrigin);
    }
    Ok(uri.origin().ascii_serialization())
}

pub fn now_ms() -> u64 {
    kiana_ai::model_catalog::now_epoch_millis().max(0) as u64
}

/// No Debug or Serialize implementation. A device bearer must never be
/// included by a generic CLI inspector, diagnostics dump or backup.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceSession {
    pub origin: String,
    pub account_id: String,
    pub device_id: String,
    pub expires_at_ms: u64,
    token: String,
}

impl Drop for DeviceSession {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

impl DeviceSession {
    pub fn new(
        origin: &str,
        account_id: String,
        device_id: String,
        expires_at_ms: u64,
        token: String,
    ) -> Result<Self, CloudError> {
        let session = Self {
            origin: validate_origin(origin)?,
            account_id,
            device_id,
            expires_at_ms,
            token,
        };
        session.validate()?;
        Ok(session)
    }

    fn validate(&self) -> Result<(), CloudError> {
        let prefix = format!("kds1.{}.", self.device_id);
        if self.origin != validate_origin(&self.origin)?
            || !valid_uuid(&self.account_id)
            || !valid_uuid(&self.device_id)
            || !self.token.strip_prefix(&prefix).is_some_and(|secret| {
                secret.len() == 43
                    && secret
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
        {
            return Err(CloudError::InvalidCredential);
        }
        Ok(())
    }

    pub fn access_token(&self) -> &str {
        &self.token
    }

    pub fn relay_url(&self) -> String {
        format!("{}{RELAY_ROUTE}", self.origin.replacen("http", "ws", 1))
    }

    pub fn gateway_url(&self) -> String {
        format!("{}/v1", self.origin)
    }

    pub fn save(&self) -> Result<(), CloudError> {
        self.save_to(&session_path())
    }

    fn save_to(&self, path: &Path) -> Result<(), CloudError> {
        self.validate()?;
        if self.expires_at_ms <= now_ms() {
            return Err(CloudError::SessionExpired);
        }
        let parent = path.parent().ok_or(CloudError::InvalidPath)?;
        fs::create_dir_all(parent).map_err(|source| CloudError::Io {
            context: "create_dir",
            path: parent.display().to_string(),
            source,
        })?;
        let mut record = json!({
            "origin": self.origin,
            "deviceId": self.device_id,
            "accountId": self.account_id,
            "expiresAtMs": self.expires_at_ms,
            "token": self.token,
        });
        let bytes = Zeroizing::new(kiana_json::js_object::stringify(&record));
        if let Value::String(token) = &mut record["token"] {
            token.zeroize();
        }
        write_atomic(path, bytes.as_bytes(), AtomicWriteMode::Private).map_err(|source| {
            CloudError::Io {
                context: "write",
                path: path.display().to_string(),
                source,
            }
        })
    }

    /// Bind every authenticated request to this enrollment. Callers supply a
    /// path, never a new hostname. Redirects are not followed even on 307.
    pub fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, CloudError> {
        if is_offline_mode_enabled() {
            return Err(CloudError::Offline);
        }
        if self.expires_at_ms <= now_ms() {
            return Err(CloudError::SessionExpired);
        }
        if !path.starts_with('/') || path.starts_with("//") || path.contains(['\\', '#']) {
            return Err(CloudError::InvalidPath);
        }
        let url =
            Url::parse(&format!("{}{path}", self.origin)).map_err(|_| CloudError::InvalidPath)?;
        if url.origin().ascii_serialization() != self.origin {
            return Err(CloudError::InvalidOrigin);
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(CloudError::ClientBuild)?;
        Ok(client.request(method, url).bearer_auth(&self.token))
    }

    pub async fn update_executor(
        &self,
        projects: &[String],
        descriptions: &std::collections::BTreeMap<String, String>,
        capabilities: &[MeshCapability],
        allow_write: bool,
        allow_network: bool,
        not_ready: Option<&str>,
    ) -> Result<(), CloudError> {
        let mut body = json!({ "projects": projects, "capabilities": capabilities,
            "allowWrite": allow_write, "allowNetwork": allow_network });
        if !descriptions.is_empty() {
            body["descriptions"] = json!(descriptions);
        }
        // 就绪时不上报这两个字段，旧云端仍按已就绪处理；未就绪时只传固定原因类别，
        // 不传本地路径或上游报错原文。
        if let Some(reason) = not_ready {
            body["ready"] = json!(false);
            body["reason"] = json!(reason);
        }
        let request = self
            .request(Method::PUT, "/api/devices/self/executor")?
            .header("Content-Type", "application/json")
            .body(kiana_json::js_object::stringify(&body));
        account_request(request).await.map(|_| ())
    }

    pub async fn devices(&self) -> Result<Value, CloudError> {
        account_request(self.request(Method::GET, "/api/devices")?).await
    }

    pub async fn revoke(&self, id: &str) -> Result<(), CloudError> {
        if !valid_uuid(id) {
            return Err(CloudError::InvalidDeviceId);
        }
        account_request(self.request(Method::DELETE, &format!("/api/devices/{id}"))?).await?;
        if id == self.device_id
            && load_device_session()?.is_some_and(|active| active.device_id == id)
        {
            forget_device_session()?;
        }
        Ok(())
    }
}

fn valid_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value)
        .is_ok_and(|id| id.hyphenated().to_string() == value && !id.is_nil())
}

pub async fn account_request(request: RequestBuilder) -> Result<Value, CloudError> {
    let mut response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            CloudError::Timeout(error)
        } else {
            CloudError::Network(error)
        }
    })?;
    let status = response.status().as_u16();
    match status {
        204 => return Ok(Value::Null),
        200..=299 => {}
        401 => return Err(CloudError::SessionExpired),
        403 => return Err(CloudError::Forbidden),
        429 => return Err(CloudError::RateLimited),
        500..=599 => return Err(CloudError::Server { status }),
        _ => return Err(CloudError::HttpStatus { status }),
    }
    let mut body = Vec::new();
    while let Some(part) = response
        .chunk()
        .await
        .map_err(CloudError::ResponseInterrupted)?
    {
        if body.len().saturating_add(part.len()) > 2 * 1024 * 1024 {
            return Err(CloudError::ResponseTooLarge {
                limit: 2 * 1024 * 1024,
            });
        }
        body.extend_from_slice(&part);
    }
    serde_json::from_slice(&body).map_err(CloudError::InvalidResponse)
}

fn session_path() -> PathBuf {
    get_agent_dir().join("device-session.json")
}

pub fn load_device_session() -> Result<Option<DeviceSession>, CloudError> {
    load_from(&session_path(), now_ms())
}

pub fn has_device_session() -> bool {
    load_device_session().is_ok_and(|s| s.is_some())
}

pub fn is_hosted_model(model: &kiana_ai::Model) -> bool {
    model.provider == CLOUD_PROVIDER
        && load_device_session().ok().flatten().is_some_and(|s| {
            kiana_protocol::hosted::base_url(&s.origin, &model.api)
                .is_some_and(|url| url == model.base_url)
        })
}

pub fn forget_device_session() -> Result<(), CloudError> {
    match fs::remove_file(session_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(CloudError::Io {
            context: "remove",
            path: session_path().display().to_string(),
            source,
        }),
    }
}

fn load_from(path: &Path, now: u64) -> Result<Option<DeviceSession>, CloudError> {
    let corrupt = |source: Option<serde_json::Error>| CloudError::CorruptCredentials {
        path: path.display().to_string(),
        source,
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        return Err(corrupt(None));
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(CloudError::Io {
                context: "read",
                path: path.display().to_string(),
                source,
            });
        }
    };
    let meta = file.metadata().map_err(|source| CloudError::Io {
        context: "read",
        path: path.display().to_string(),
        source,
    })?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(corrupt(None));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(corrupt(None));
        }
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| CloudError::Io {
            context: "read",
            path: path.display().to_string(),
            source,
        })?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(corrupt(None));
    }
    let session: DeviceSession = serde_json::from_slice(&bytes).map_err(|e| corrupt(Some(e)))?;
    session.validate()?;
    Ok((session.expires_at_ms > now).then_some(session))
}

#[cfg(test)]
mod tests;
