//! 进程级共享 HTTP 客户端（代理、idle 超时、TLS 与默认请求头）。
//!
//! 下游（`kiana-config`/`kiana-server`/本 crate 的 version-check 与 tools-manager）统一通过
//! [`shared_http_client`] 取同一个实例，代理、TLS 与超时行为一致。
//!
//! ## 代理环境变量与协议语义
//!
//! - HTTP 代理：`http_proxy ?? HTTP_PROXY`（**小写优先**，空串算“存在”且禁用代理）；
//! - HTTPS 代理：`https_proxy ?? HTTPS_PROXY`；未设置时**回退到 HTTP 代理**；
//! - `NO_PROXY`/`no_proxy`（小写优先）：按 `[,\s]` 切分，支持 `host:port`、`[::1]:443`、
//!   `*.example.com`/`.example.com` 与子域后缀匹配、原始值等于 `*` 时永不代理；
//! - 支持的代理协议：`http://`、`https://`、`socks5://`、`socks5h://`、`socks://`（SOCKS5
//!   统一归一化为远端 DNS 解析 `socks5h://`，缺端口默认 `1080`）；校验失败时指明来源变量、
//!   脱敏代理账密并给出合法格式示例；
//! - 没有任何代理变量时显式 [`ClientBuilder::no_proxy`]，关闭 `reqwest` 的 `system-proxy`
//!   自动探测；
//! - 默认请求头使用原生 `kiana/<VERSION> (<os>; rust; <arch>)` `User-Agent`，不发送浏览器/JS
//!   运行时残影头。
//!
//! ## 执行流程与共享状态
//!
//! The dispatcher reuses clients by idle timeout, proxy snapshot, and TLS fingerprint. A write
//! lock serializes construction and publishes both redirect policies together. A rejected policy
//! blocks new client acquisitions. Existing client handles keep their established configuration.
//!
//! 代理配置存于进程内。每个协议依次使用 CLI 覆盖、小写环境变量、大写环境变量和
//! 设置文件的回退值。HTTPS 无代理时沿用 HTTP 代理。

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Certificate, Client, ClientBuilder, Identity};

mod proxy;
mod slot;

use proxy::ProxySetting;
pub use proxy::redact_proxy_url;
pub(crate) use proxy::{ActiveProxyInfo, ResolvedProxy};

/// `DEFAULT_HTTP_IDLE_TIMEOUT_MS`（TS 逐字）。
pub const DEFAULT_HTTP_IDLE_TIMEOUT_MS: i64 = 300_000;

/// `HTTP_IDLE_TIMEOUT_CHOICES` 的一项（TS 的 `{label, timeoutMs}`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpIdleTimeoutChoice {
    /// 菜单展示文案（逐字）。
    pub label: &'static str,
    /// 毫秒；`0` 表示 disabled。
    pub timeout_ms: i64,
}

/// `HTTP_IDLE_TIMEOUT_CHOICES`（5 项，顺序与 label/timeoutMs 逐字）。
pub const HTTP_IDLE_TIMEOUT_CHOICES: [HttpIdleTimeoutChoice; 5] = [
    HttpIdleTimeoutChoice {
        label: "30 sec",
        timeout_ms: 30_000,
    },
    HttpIdleTimeoutChoice {
        label: "1 min",
        timeout_ms: 60_000,
    },
    HttpIdleTimeoutChoice {
        label: "2 min",
        timeout_ms: 120_000,
    },
    HttpIdleTimeoutChoice {
        label: "5 min",
        timeout_ms: 300_000,
    },
    HttpIdleTimeoutChoice {
        label: "disabled",
        timeout_ms: 0,
    },
];

/// Failure to configure the dispatcher. The display text is separate from the stable code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpDispatcherError {
    code: HttpDispatcherErrorCode,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpDispatcherErrorCode {
    InvalidTimeout,
    InvalidProxyUrl,
    InvalidProxyProtocol,
    Tls(TlsErrorCode),
    ClientBuildFailed,
    Other,
}

impl HttpDispatcherErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidTimeout => "http_invalid_idle_timeout",
            Self::InvalidProxyUrl => "http_invalid_proxy_url",
            Self::InvalidProxyProtocol => "http_invalid_proxy_protocol",
            Self::Tls(code) => code.as_str(),
            Self::ClientBuildFailed => "http_client_build_failed",
            Self::Other => "http_configuration_failed",
        }
    }
}

impl HttpDispatcherError {
    /// 用消息构造（`Display` 原样输出）。
    pub fn new(message: impl Into<String>) -> Self {
        Self::with_code(HttpDispatcherErrorCode::Other, message)
    }

    fn with_code(code: HttpDispatcherErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> HttpDispatcherErrorCode {
        self.code
    }

    /// `error.message`。
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for HttpDispatcherError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for HttpDispatcherError {}

impl From<TlsConfigError> for HttpDispatcherError {
    fn from(error: TlsConfigError) -> Self {
        Self::with_code(HttpDispatcherErrorCode::Tls(error.code), error.to_string())
    }
}

/// Stable error codes for TLS input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsErrorCode {
    CaReadFailed,
    CaParseFailed,
    ClientCertReadFailed,
    ClientKeyReadFailed,
    ClientKeyEncrypted,
}

impl TlsErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CaReadFailed => "tls_ca_read_failed",
            Self::CaParseFailed => "tls_ca_parse_failed",
            Self::ClientCertReadFailed => "tls_client_cert_read_failed",
            Self::ClientKeyReadFailed => "tls_client_key_read_failed",
            Self::ClientKeyEncrypted => "tls_client_key_encrypted",
        }
    }
}

impl std::fmt::Display for TlsErrorCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message}")]
pub struct TlsConfigError {
    pub code: TlsErrorCode,
    pub message: String,
}

#[derive(Clone, Default)]
pub struct TlsSettingsInput {
    pub ca_file: Option<PathBuf>,
    pub client_cert: Option<PathBuf>,
    pub client_key: Option<PathBuf>,
    pub client_key_passphrase: Option<String>,
    pub ca_from_untrusted_project: bool,
}

#[derive(Clone, Default)]
pub struct TlsEnvInput {
    pub extra_ca_certs: Option<PathBuf>,
    pub client_cert: Option<PathBuf>,
    pub client_key: Option<PathBuf>,
    pub client_key_passphrase: Option<String>,
}

impl TlsEnvInput {
    /// Snapshot the TLS environment before resolving options.
    pub fn from_env() -> Self {
        fn read(name: &str) -> Option<OsString> {
            std::env::var_os(name).filter(|value| !value.is_empty())
        }
        Self {
            extra_ca_certs: read("NODE_EXTRA_CA_CERTS").map(PathBuf::from),
            client_cert: read("CLAUDE_CODE_CLIENT_CERT").map(PathBuf::from),
            client_key: read("CLAUDE_CODE_CLIENT_KEY").map(PathBuf::from),
            client_key_passphrase: read("CLAUDE_CODE_CLIENT_KEY_PASSPHRASE")
                .map(|value| value.to_string_lossy().into_owned()),
        }
    }
}

/// Resolved TLS material and diagnostics. Resolve again to pick up changes to files.
#[derive(Clone)]
pub struct TlsOptions {
    pub extra_roots: Vec<Certificate>,
    pub client_identity: Option<Identity>,
    pub merges_platform_roots: bool,
    pub warnings: Vec<String>,
    fingerprint: TlsFingerprint,
}

impl TlsOptions {
    pub fn fingerprint(&self) -> &TlsFingerprint {
        &self.fingerprint
    }

    fn covers_tls_material(&self) -> bool {
        self.fingerprint.ca_count == self.extra_roots.len()
            && self.fingerprint.identity_files.is_some() == self.client_identity.is_some()
    }

    fn apply_to(&self, builder: ClientBuilder) -> ClientBuilder {
        let roots = self.extra_roots.clone();
        let builder = if self.merges_platform_roots {
            builder.tls_certs_merge(roots)
        } else {
            builder.tls_certs_only(roots)
        };
        match &self.client_identity {
            Some(identity) => builder.identity(identity.clone()),
            None => builder,
        }
    }
}

impl Default for TlsOptions {
    fn default() -> Self {
        Self {
            extra_roots: Vec::new(),
            client_identity: None,
            merges_platform_roots: true,
            warnings: Vec::new(),
            fingerprint: TlsFingerprint::default(),
        }
    }
}

impl std::fmt::Debug for TlsOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TlsOptions")
            .field("extra_roots", &self.extra_roots.len())
            .field("has_client_identity", &self.client_identity.is_some())
            .field("merges_platform_roots", &self.merges_platform_roots)
            .field("warning_count", &self.warnings.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct TlsFingerprint {
    ca_files: Vec<TlsFileFingerprint>,
    ca_count: usize,
    identity_files: Option<[TlsFileFingerprint; 2]>,
}

#[derive(Clone, PartialEq, Eq)]
struct TlsFileFingerprint {
    path: OsString,
    len: usize,
    digest: u64,
}

impl TlsFileFingerprint {
    fn new(path: &Path, bytes: &[u8]) -> Self {
        // FNV-1a gives a deterministic cache key without retaining the PEM bytes.
        let digest = bytes.iter().fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        });
        Self {
            path: path.as_os_str().to_owned(),
            len: bytes.len(),
            digest,
        }
    }
}

/// Resolve explicit settings and environment snapshots using the contents of their TLS files.
pub fn resolve_tls_options(
    settings: &TlsSettingsInput,
    env: &TlsEnvInput,
) -> Result<TlsOptions, TlsConfigError> {
    let mut tls = TlsOptions::default();
    if let Some(path) = settings.ca_file.as_deref() {
        if settings.ca_from_untrusted_project {
            tls.warnings.push(format!(
                "Ignoring http.caFile from an untrusted project: {}",
                path.display()
            ));
        } else {
            load_ca_bundle(&mut tls, "http.caFile", path)?;
        }
    }
    if let Some(path) = env.extra_ca_certs.as_deref() {
        load_ca_bundle(&mut tls, "NODE_EXTRA_CA_CERTS", path)?;
    }
    let settings_identity = IdentityInput {
        cert: settings.client_cert.as_deref(),
        key: settings.client_key.as_deref(),
        has_passphrase: settings.client_key_passphrase.is_some(),
        cert_name: "http.clientCert",
        key_name: "http.clientKey",
        passphrase_name: "http.clientKeyPassphrase",
    };
    tls.client_identity = if settings_identity.is_configured() {
        settings_identity.load(&mut tls)?
    } else {
        let env_identity = IdentityInput {
            cert: env.client_cert.as_deref(),
            key: env.client_key.as_deref(),
            has_passphrase: env.client_key_passphrase.is_some(),
            cert_name: "CLAUDE_CODE_CLIENT_CERT",
            key_name: "CLAUDE_CODE_CLIENT_KEY",
            passphrase_name: "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
        };
        env_identity.load(&mut tls)?
    };
    Ok(tls)
}

fn tls_file_error(
    code: TlsErrorCode,
    name: &str,
    path: &Path,
    detail: impl std::fmt::Display,
) -> TlsConfigError {
    TlsConfigError {
        code,
        message: format!("{name} ({}): {detail}", path.display()),
    }
}

fn load_ca_bundle(tls: &mut TlsOptions, name: &str, path: &Path) -> Result<(), TlsConfigError> {
    let bytes = fs::read(path)
        .map_err(|error| tls_file_error(TlsErrorCode::CaReadFailed, name, path, error))?;
    let invalid = || {
        tls_file_error(
            TlsErrorCode::CaParseFailed,
            name,
            path,
            "expected a PEM bundle containing valid certificates",
        )
    };
    let roots = Certificate::from_pem_bundle(&bytes).map_err(|_| invalid())?;
    if roots.is_empty() {
        return Err(invalid());
    }
    // The PEM parser decodes base64. The Rustls root store also checks the decoded DER.
    Client::builder()
        .no_proxy()
        .tls_certs_only(roots.clone())
        .build()
        .map_err(|_| invalid())?;
    tls.extra_roots.extend(roots);
    tls.fingerprint.ca_count = tls.extra_roots.len();
    tls.fingerprint
        .ca_files
        .push(TlsFileFingerprint::new(path, &bytes));
    Ok(())
}

struct IdentityInput<'a> {
    cert: Option<&'a Path>,
    key: Option<&'a Path>,
    has_passphrase: bool,
    cert_name: &'static str,
    key_name: &'static str,
    passphrase_name: &'static str,
}

impl IdentityInput<'_> {
    fn is_configured(&self) -> bool {
        self.cert.is_some() || self.key.is_some() || self.has_passphrase
    }

    fn load(&self, tls: &mut TlsOptions) -> Result<Option<Identity>, TlsConfigError> {
        use TlsErrorCode::{ClientCertReadFailed, ClientKeyEncrypted, ClientKeyReadFailed};

        let cert_name = self.cert_name;
        let key_name = self.key_name;
        let encrypted = || TlsConfigError {
            code: ClientKeyEncrypted,
            message: format!(
                "{key_name}: passphrase-encrypted client keys are not supported ({} is unsupported)",
                self.passphrase_name
            ),
        };
        if self.has_passphrase {
            return Err(encrypted());
        }
        let (cert_path, key_path) = match (self.cert, self.key) {
            (None, None) => return Ok(None),
            (Some(cert), Some(key)) => (cert, key),
            (cert, _) => {
                return Err(TlsConfigError {
                    code: if cert.is_some() {
                        ClientKeyReadFailed
                    } else {
                        ClientCertReadFailed
                    },
                    message: format!("{cert_name} and {key_name} must be provided together"),
                });
            }
        };
        let mut cert = fs::read(cert_path)
            .map_err(|error| tls_file_error(ClientCertReadFailed, cert_name, cert_path, error))?;
        if !Certificate::from_pem_bundle(&cert).is_ok_and(|certs| !certs.is_empty()) {
            return Err(tls_file_error(
                ClientCertReadFailed,
                cert_name,
                cert_path,
                "expected a PEM certificate",
            ));
        }
        let key_error = |error| tls_file_error(ClientKeyReadFailed, key_name, key_path, error);
        let mut key_file = File::open(key_path).map_err(key_error)?;
        let mut key = Vec::new();
        key_file.read_to_end(&mut key).map_err(key_error)?;
        if is_encrypted_private_key(&key) {
            return Err(encrypted());
        }
        let invalid = || TlsConfigError {
            code: ClientKeyReadFailed,
            message: format!(
                "{cert_name} ({}) and {key_name} ({}): expected a valid PEM certificate and matching private key",
                cert_path.display(),
                key_path.display()
            ),
        };
        if !key.split(|&byte| byte == b'\n').any(|line| {
            matches!(
                line.trim_ascii(),
                b"-----BEGIN PRIVATE KEY-----"
                    | b"-----BEGIN RSA PRIVATE KEY-----"
                    | b"-----BEGIN EC PRIVATE KEY-----"
            )
        }) {
            return Err(invalid());
        }
        let fingerprint = [
            TlsFileFingerprint::new(cert_path, &cert),
            TlsFileFingerprint::new(key_path, &key),
        ];
        cert.push(b'\n');
        cert.extend_from_slice(&key);
        let identity = Identity::from_pem(&cert).map_err(|_| invalid())?;
        // Identity::from_pem only parses the blocks. Rustls validates their pairing at build time.
        Client::builder()
            .no_proxy()
            .tls_certs_only([])
            .identity(identity.clone())
            .build()
            .map_err(|_| invalid())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if key_file
                .metadata()
                .is_ok_and(|metadata| metadata.permissions().mode() & 0o004 != 0)
            {
                tls.warnings.push(format!(
                    "{key_name} ({}): client key is world-readable",
                    key_path.display()
                ));
            }
        }
        tls.fingerprint.identity_files = Some(fingerprint);
        Ok(Some(identity))
    }
}

fn is_encrypted_private_key(key: &[u8]) -> bool {
    let mut legacy_headers = false;
    for line in key.split(|&byte| byte == b'\n').map(<[u8]>::trim_ascii) {
        match line {
            b"-----BEGIN ENCRYPTED PRIVATE KEY-----" => return true,
            b"-----BEGIN RSA PRIVATE KEY-----"
            | b"-----BEGIN EC PRIVATE KEY-----"
            | b"-----BEGIN DSA PRIVATE KEY-----" => legacy_headers = true,
            _ if legacy_headers => {
                if let Some(value) = line.strip_prefix(b"Proc-Type:") {
                    let mut fields = value.splitn(2, |&byte| byte == b',');
                    if fields
                        .next()
                        .is_some_and(|version| version.trim_ascii() == b"4")
                        && fields
                            .next()
                            .is_some_and(|kind| kind.trim_ascii() == b"ENCRYPTED")
                    {
                        return true;
                    }
                }
                legacy_headers = line.contains(&b':');
            }
            _ => {}
        }
    }
    false
}

/// Node `fetch` 的最大重定向次数（WHATWG Fetch：第 20 次重定向后报网络错误）。
const MAX_REDIRECTS: usize = 20;

/// `parseHttpIdleTimeoutMs(value)`。
///
/// 复刻 TS 的递归结构：字符串先 `trim()`，`disabled`（大小写不敏感）→ `0`，空串 → `None`，
/// 其余按 ECMAScript `Number(string)` 再走数字分支；数字要求有限且 `>= 0`，然后 `floor`；
/// 其它类型（bool/null/数组/对象）→ `None`。
///
/// 返回值是 JS `number`（`f64`）：`Math.floor` 对任意有限值都原样返回，`1e19` 之类的
/// 大值不会截断（早先返回 `i64` 时会在 2^63 处饱和，导致 `format_http_idle_timeout_ms`
/// 打印出与 TS 不同的秒数）。
pub fn parse_http_idle_timeout_ms(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::String(text) => {
            // `String.prototype.trim()` 的字符集（含 U+FEFF，不含 U+0085）。
            let trimmed = kiana_json::js_trim(text);
            if trimmed.to_lowercase() == "disabled" {
                return Some(0.0);
            }
            if trimmed.is_empty() {
                return None;
            }
            number_to_timeout(kiana_json::parse_js_number(trimmed))
        }
        serde_json::Value::Number(number) => number_to_timeout(number.as_f64()?),
        _ => None,
    }
}

/// `Math.floor` + `Number.isFinite` + `>= 0` 的 `number` 分支。
fn number_to_timeout(value: f64) -> Option<f64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some(value.floor())
}

/// `formatHttpIdleTimeoutMs(ms)`。
///
/// 严格相等命中 [`HTTP_IDLE_TIMEOUT_CHOICES`] 时返回 label；否则 `` `${ms / 1000} sec` ``，
/// 数字按 JS `Number::toString` 格式化（`kiana_json::format_js_number`：整数不带 `.0`，
/// `1500` → `"1.5 sec"`）。入参是 JS `number`（`f64`），除法与格式化与 TS 同精度。
pub fn format_http_idle_timeout_ms(timeout_ms: f64) -> String {
    if let Some(choice) = HTTP_IDLE_TIMEOUT_CHOICES
        .iter()
        .find(|choice| choice.timeout_ms as f64 == timeout_ms)
    {
        return choice.label.to_string();
    }
    let seconds = timeout_ms / 1000.0;
    format!("{} sec", kiana_json::format_js_number(seconds))
}

#[derive(Default)]
struct ProxySettings {
    fallback: Option<String>,
    forced: Option<String>,
}

static PROXY_SETTINGS: LazyLock<RwLock<ProxySettings>> =
    LazyLock::new(|| RwLock::new(ProxySettings::default()));

/// Supply the dispatcher fallback when neither environment spelling is set.
pub fn apply_http_proxy_settings(http_proxy: Option<&str>) {
    PROXY_SETTINGS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .fallback = http_proxy
        .map(kiana_json::js_trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
}

/// Override HTTP and HTTPS proxies, including an explicit empty value.
pub fn apply_http_proxy_settings_override(http_proxy: &str) {
    PROXY_SETTINGS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .forced = Some(kiana_json::js_trim(http_proxy).to_owned());
}

pub use slot::{
    configure_http_dispatcher, configure_http_dispatcher_with_tls, http_idle_read_timeout,
    redirect_manual_http_client, shared_http_client, try_shared_http_client, with_shared_tls,
};
pub(crate) use slot::{redirect_manual_http_client_with_proxy, try_shared_http_client_with_proxy};

/// 默认单连接建立超时（覆盖 DNS 后的 TCP/TLS 与代理隧道）。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

fn default_user_agent() -> reqwest::header::HeaderValue {
    let user_agent = crate::changelog::get_kiana_user_agent(crate::config::VERSION);
    reqwest::header::HeaderValue::from_str(&user_agent).unwrap_or_else(|_| {
        reqwest::header::HeaderValue::from_static(concat!("kiana/", env!("CARGO_PKG_VERSION")))
    })
}

/// 进程级共享客户端的原生默认请求头。
fn client_default_headers() -> reqwest::header::HeaderMap {
    use reqwest::header::{HeaderMap, HeaderValue};
    let mut headers = HeaderMap::new();
    headers.insert(reqwest::header::USER_AGENT, default_user_agent());
    headers.insert(reqwest::header::ACCEPT, HeaderValue::from_static("*/*"));
    headers.insert(
        reqwest::header::ACCEPT_LANGUAGE,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        reqwest::header::ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, deflate"),
    );
    headers
}

/// 构造 client：`read_timeout`（`None` = 不设）、重定向策略、HTTP/1、环境代理与 TLS。
fn build_client(
    read_timeout: Option<Duration>,
    redirect: Policy,
    proxy: &ResolvedProxy,
    tls: &TlsOptions,
) -> Result<Client, HttpDispatcherError> {
    #[cfg(test)]
    CLIENT_BUILDS.set(CLIENT_BUILDS.get() + 1);
    let mut builder = tls
        .apply_to(Client::builder())
        .redirect(redirect)
        .http1_only()
        .default_headers(client_default_headers())
        .connect_timeout(CONNECT_TIMEOUT);
    if let Some(read_timeout) = read_timeout {
        builder = builder.read_timeout(read_timeout);
    }
    builder = proxy.apply_to(builder);
    builder.build().map_err(|error| {
        HttpDispatcherError::with_code(
            HttpDispatcherErrorCode::ClientBuildFailed,
            error.to_string(),
        )
    })
}

#[derive(PartialEq, Eq)]
struct ProxyEnv {
    http: Option<ProxySetting>,
    https: Option<ProxySetting>,
    no_proxy: String,
}

impl ProxyEnv {
    fn read() -> Self {
        let state = PROXY_SETTINGS.read().unwrap_or_else(|e| e.into_inner());
        Self::from_settings(&state, env_proxy)
    }

    fn from_settings(
        state: &ProxySettings,
        env: impl Fn(&'static str, &'static str) -> Option<ProxySetting>,
    ) -> Self {
        let read = |lower: &'static str, upper: &'static str| {
            state
                .forced
                .as_ref()
                .map(|value| ProxySetting {
                    source: "http.proxy",
                    value: value.clone(),
                })
                .or_else(|| {
                    env(lower, upper).or_else(|| {
                        state.fallback.as_ref().map(|value| ProxySetting {
                            source: "http.proxy",
                            value: value.clone(),
                        })
                    })
                })
                .filter(|setting| !setting.value.is_empty())
        };
        let http = read("http_proxy", "HTTP_PROXY");
        let https = read("https_proxy", "HTTPS_PROXY").or_else(|| http.clone());
        let no_proxy = if http.is_some() || https.is_some() {
            env("no_proxy", "NO_PROXY")
                .map(|setting| setting.value)
                .unwrap_or_default()
        } else {
            String::new()
        };
        Self {
            http,
            https,
            no_proxy,
        }
    }
}

/// Prefer the lowercase variable, including an explicitly empty value, and record the source.
fn env_proxy(lower: &'static str, upper: &'static str) -> Option<ProxySetting> {
    if let Some(value) = std::env::var_os(lower) {
        return Some(ProxySetting {
            source: lower,
            value: value.to_string_lossy().into_owned(),
        });
    }
    std::env::var_os(upper).map(|value| ProxySetting {
        source: upper,
        value: value.to_string_lossy().into_owned(),
    })
}

#[cfg(test)]
std::thread_local! {
    static CLIENT_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::proxy::{NoProxyPolicy, normalize_request_hostname, parse_proxy_url};
    use super::slot::{DispatcherSlot, configure_shared_client};
    use super::*;

    #[test]
    fn proxy_cli_environment_and_fallback_precedence() {
        let reads = |lower: &'static str, upper: &'static str| {
            [("http_proxy", "lower"), ("HTTP_PROXY", "upper")]
                .iter()
                .find(|(name, _)| *name == lower)
                .or_else(|| {
                    [("HTTP_PROXY", "upper")]
                        .iter()
                        .find(|(name, _)| *name == upper)
                })
                .map(|(name, v)| ProxySetting {
                    source: name,
                    value: (*v).to_string(),
                })
        };
        let mut state = ProxySettings {
            fallback: Some("settings".into()),
            forced: None,
        };
        let effective = ProxyEnv::from_settings(&state, reads);
        assert_eq!(
            effective
                .http
                .as_ref()
                .map(|s| (s.source, s.value.as_str())),
            Some(("http_proxy", "lower"))
        );
        assert_eq!(
            effective
                .https
                .as_ref()
                .map(|s| (s.source, s.value.as_str())),
            Some(("http.proxy", "settings"))
        );
        state.forced = Some("cli".into());
        let effective = ProxyEnv::from_settings(&state, reads);
        assert_eq!(
            effective.http.as_ref().map(|s| s.value.as_str()),
            Some("cli")
        );
        assert_eq!(
            effective.https.as_ref().map(|s| s.value.as_str()),
            Some("cli")
        );
        state.forced = Some(String::new());
        let effective = ProxyEnv::from_settings(&state, reads);
        assert!(effective.http.is_none() && effective.https.is_none());
    }

    #[test]
    fn concurrent_proxy_updates_publish_both_protocols_together() {
        std::thread::scope(|scope| {
            for proxy in ["http://first", "http://second"] {
                scope.spawn(move || {
                    for _ in 0..100 {
                        apply_http_proxy_settings_override(proxy);
                        let snapshot = ProxyEnv::read();
                        assert_eq!(snapshot.http, snapshot.https);
                        assert!(matches!(
                            snapshot.http.as_ref().map(|s| s.value.as_str()),
                            Some("http://first" | "http://second")
                        ));
                    }
                });
            }
        });
        *PROXY_SETTINGS.write().unwrap() = ProxySettings::default();
    }

    #[test]
    fn proxy_changes_replace_client_only_after_success() {
        let slot = RwLock::new(DispatcherSlot::default());
        let tls = TlsOptions::default();
        let configure = |url: &str| {
            let setting = ProxySetting {
                source: "HTTP_PROXY",
                value: url.to_owned(),
            };
            configure_shared_client(
                &slot,
                DEFAULT_HTTP_IDLE_TIMEOUT_MS,
                || ProxyEnv {
                    http: Some(setting.clone()),
                    https: Some(setting),
                    no_proxy: String::new(),
                },
                Some(&tls),
            )
        };
        let first = configure("http://127.0.0.1:17891").unwrap();
        let second = configure("http://127.0.0.1:17892").unwrap();
        assert!(!Arc::ptr_eq(&first, &second));

        let error = configure("http://").unwrap_err();
        assert_eq!(error.code(), HttpDispatcherErrorCode::InvalidProxyUrl);
        assert!(error.to_string().contains("Invalid HTTP_PROXY"));
        assert!(error.to_string().contains("missing host"));
        assert!(Arc::ptr_eq(
            &second,
            &configure("http://127.0.0.1:17892").unwrap()
        ));
    }

    fn should_proxy(raw: &str, hostname: &str, port: u16) -> bool {
        NoProxyPolicy::parse(raw).should_proxy(&normalize_request_hostname(hostname), port)
    }

    #[test]
    fn parses_no_proxy_entries() {
        assert!(should_proxy("", "example.com", 443));
        assert!(should_proxy("   ", "example.com", 443));
        assert!(!should_proxy("*", "example.com", 443));
        assert!(should_proxy(" * ", "example.com", 443));
        assert!(!should_proxy("localhost:8080", "localhost", 8080));
        assert!(should_proxy("localhost:8080", "localhost", 8081));
        assert!(!should_proxy("localhost", "localhost", 1234));
        assert!(!should_proxy(
            "a.example b.example,\tc.example",
            "b.example",
            80
        ));
        assert!(!should_proxy("a.example\u{FEFF}b.example", "b.example", 80));
        assert!(should_proxy("a\u{0085}b", "a", 80));
        assert!(!should_proxy("a\u{0085}b", "a\u{0085}b", 80));
        assert!(!should_proxy("*.example.com", "api.example.com", 443));
        assert!(!should_proxy("*.example.com", "example.com", 443));
        assert!(!should_proxy(".example.com", "deep.api.example.com", 443));
        assert!(should_proxy("example.com", "notexample.com", 443));
        assert!(should_proxy("example.com", "badexample.com", 443));
        assert!(!should_proxy("example.com.", "example.com", 443));
        assert!(!should_proxy("example.com", "example.com.", 443));
        assert!(!should_proxy("[::1]:443", "::1", 443));
        assert!(should_proxy("[::1]:443", "::1", 80));
        assert!(!should_proxy("::1", "::1", 80));
        assert!(!should_proxy("::1", "[::1]", 80));
        assert!(!should_proxy("[::1]", "[::1]", 80));
        assert!(should_proxy("10.0.0.0/8", "10.0.0.1", 80));
    }

    #[test]
    fn parses_no_proxy_entries_into_hostnames_and_ports() {
        let policy =
            NoProxyPolicy::parse("Example.COM:8080, [::1]:443, *.Foo.Example., 10.0.0.0/8");
        let entries: Vec<(&str, u64)> = policy
            .entries
            .iter()
            .map(|entry| (entry.hostname.as_str(), entry.port))
            .collect();
        assert_eq!(
            entries,
            vec![
                ("example.com", 8080),
                ("::1", 443),
                ("foo.example", 0),
                ("10.0.0.0/8", 0),
            ]
        );
    }

    #[test]
    fn proxy_urls_parse_socks5h_and_redact_credentials_on_errors() {
        assert_eq!(
            parse_proxy_url("HTTP_PROXY", "http://127.0.0.1:7890")
                .expect("http")
                .as_str(),
            "http://127.0.0.1:7890/"
        );
        assert_eq!(
            parse_proxy_url("HTTPS_PROXY", "https://proxy.example:8443")
                .expect("https")
                .as_str(),
            "https://proxy.example:8443/"
        );
        assert_eq!(
            parse_proxy_url("HTTPS_PROXY", "socks5h://127.0.0.1:1080")
                .expect("socks5h")
                .as_str(),
            "socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            parse_proxy_url("HTTPS_PROXY", "socks5h://proxy.example")
                .expect("socks5h default port")
                .as_str(),
            "socks5h://proxy.example:1080"
        );
        assert_eq!(
            parse_proxy_url("HTTP_PROXY", "socks5://127.0.0.1:1080")
                .expect("socks5")
                .as_str(),
            "socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            parse_proxy_url("HTTP_PROXY", "socks://proxy.example")
                .expect("socks")
                .as_str(),
            "socks5h://proxy.example:1080"
        );
        assert_eq!(
            parse_proxy_url("HTTP_PROXY", "socks5://user:pass@127.0.0.1:1080")
                .expect("socks5 auth")
                .as_str(),
            "socks5h://user:pass@127.0.0.1:1080"
        );

        let missing = parse_proxy_url("HTTPS_PROXY", "127.0.0.1:7890").unwrap_err();
        assert_eq!(missing.code(), HttpDispatcherErrorCode::InvalidProxyUrl);
        assert_eq!(
            missing.to_string(),
            "Invalid HTTPS_PROXY (\"127.0.0.1:7890\"): missing scheme. Expected http://, https://, socks5://, or socks5h:// (e.g. http://127.0.0.1:7890)."
        );

        let bad_proto =
            parse_proxy_url("HTTPS_PROXY", "ftp://alice:s3cr3t@proxy.corp:21").unwrap_err();
        assert_eq!(
            bad_proto.code(),
            HttpDispatcherErrorCode::InvalidProxyProtocol
        );
        assert!(bad_proto.to_string().contains("Invalid HTTPS_PROXY"));
        assert!(bad_proto.to_string().contains("[REDACTED]@proxy.corp:21"));
        assert!(!bad_proto.to_string().contains("alice"));
        assert!(!bad_proto.to_string().contains("s3cr3t"));
    }
}
