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

const INVALID: &str = "设备凭据无效，请重新运行 kiana login --device-code";
const MAX_BYTES: u64 = 8192;
const URL_ERROR: &str =
    "Device authorization requires an HTTPS Worker URL or a literal HTTP loopback URL";
pub mod pm;

pub const RELAY_ROUTE: &str = "/api/mesh/relay";
pub const CLOUD_PROVIDER: &str = "kiana";

/// Resolve the account service only when explicitly connecting. Unconfigured
/// builds do not inherit an unverified public host as a credential recipient.
pub fn cloud_origin() -> Result<Option<String>, &'static str> {
    resolve_origin(
        get_api_base_url().as_deref(),
        option_env!("KIANA_DEFAULT_CLOUD_ORIGIN"),
        option_env!("KIANA_CLOUD_ORIGIN"),
    )
}

// Explicit runtime configuration wins. An invalid destination must never
// silently fall through to a different issuer. Retain the old build flag for
// distributions that already package a self-hosted Kiana service.
fn resolve_origin(
    runtime: Option<&str>,
    packaged: Option<&str>,
    legacy: Option<&str>,
) -> Result<Option<String>, &'static str> {
    runtime
        .or_else(|| packaged.filter(|s| !s.is_empty()))
        .or_else(|| legacy.filter(|s| !s.is_empty()))
        .map(validate_origin)
        .transpose()
}

/// Only origins are allowed. In particular, a persisted account cannot be
/// redirected with a path prefix, URL credentials, or a new profile setting.
pub fn validate_origin(raw: &str) -> Result<String, &'static str> {
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) || raw.contains('\\') {
        return Err(URL_ERROR);
    }
    let uri = Url::parse(raw).map_err(|_| "Invalid KIANA_API_BASE_URL")?;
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
        return Err(URL_ERROR);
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
    ) -> Result<Self, &'static str> {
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

    fn validate(&self) -> Result<(), &'static str> {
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
            return Err(INVALID);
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

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&session_path())
    }

    fn save_to(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if self.expires_at_ms <= now_ms() {
            return Err(INVALID.into());
        }
        let parent = path.parent().ok_or(INVALID)?;
        fs::create_dir_all(parent).map_err(|_| "无法创建设备凭据目录")?;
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
        write_atomic(path, bytes.as_bytes(), AtomicWriteMode::Private)
            .map_err(|_| "设备凭据写入失败，请检查用户目录权限".into())
    }

    /// Bind every authenticated request to this enrollment. Callers supply a
    /// path, never a new hostname. Redirects are not followed even on 307.
    pub fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, String> {
        if is_offline_mode_enabled() {
            return Err("离线模式下已禁用云端连接".into());
        }
        if self.expires_at_ms <= now_ms() {
            return Err(INVALID.into());
        }
        if !path.starts_with('/') || path.starts_with("//") || path.contains(['\\', '#']) {
            return Err("无效的云端路径".into());
        }
        let url = Url::parse(&format!("{}{path}", self.origin)).map_err(|_| INVALID)?;
        if url.origin().ascii_serialization() != self.origin {
            return Err(INVALID.into());
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| "无法初始化云端连接")?;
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
    ) -> Result<(), String> {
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

    pub async fn devices(&self) -> Result<Value, String> {
        account_request(self.request(Method::GET, "/api/devices")?).await
    }

    pub async fn revoke(&self, id: &str) -> Result<(), String> {
        if !valid_uuid(id) {
            return Err("请提供有效的设备 ID".into());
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

pub async fn account_request(request: RequestBuilder) -> Result<Value, String> {
    let mut response = request
        .send()
        .await
        .map_err(|_| "无法连接 Kiana 云端，请检查服务地址和网络")?;
    let status = response.status().as_u16();
    match status {
        204 => return Ok(Value::Null),
        200..=299 => {}
        401 => return Err("设备登录已过期或被吊销，请运行 kiana login --device-code".into()),
        403 => {
            return Err(
                "当前设备没有操作权限。如需撤销其他设备，请在网页重新登录后打开设备页。".into(),
            );
        }
        429 => return Err("请求过于频繁或云端额度已用完，请稍后重试或查看用量".into()),
        _ => return Err(format!("云端请求失败（HTTP {status}）")),
    }
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| "云端响应中断")? {
        if body.len().saturating_add(part.len()) > 2 * 1024 * 1024 {
            return Err("云端响应超过大小限制".into());
        }
        body.extend_from_slice(&part);
    }
    serde_json::from_slice(&body).map_err(|_| "无法读取云端响应".into())
}

fn session_path() -> PathBuf {
    get_agent_dir().join("device-session.json")
}

pub fn load_device_session() -> Result<Option<DeviceSession>, String> {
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

pub fn forget_device_session() -> Result<(), String> {
    match fs::remove_file(session_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err("无法移除本机设备凭据".into()),
    }
}

fn load_from(path: &Path, now: u64) -> Result<Option<DeviceSession>, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        return Err(INVALID.into());
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(INVALID.into()),
    };
    let meta = file.metadata().map_err(|_| INVALID)?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(INVALID.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(INVALID.into());
        }
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(INVALID.into());
    }
    let session: DeviceSession = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    session.validate()?;
    Ok((session.expires_at_ms > now).then_some(session))
}

#[cfg(test)]
mod tests;
