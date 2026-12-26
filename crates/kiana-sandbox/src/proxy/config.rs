use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite};

use super::ProxyError;

/// A bidirectional byte stream owned by the host proxy.
pub trait ProxyStream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> ProxyStream for T {}

pub type BoxProxyStream = Box<dyn ProxyStream>;

/// TLS adapter from the trusted host. It must complete the handshake and
/// authenticate the supplied DNS name or IP using the host's configured trust
/// roots before returning a stream. It may use only the already connected
/// stream, and must negotiate HTTP/1.1 or no ALPN. It cannot be supplied by a
/// workspace file or subprocess.
pub trait ProxyTlsConnector: Send + Sync {
    fn connect<'a>(
        &'a self,
        verification_name: &'a str,
        stream: BoxProxyStream,
    ) -> Pin<Box<dyn Future<Output = io::Result<BoxProxyStream>> + Send + 'a>>;
}

/// Version of the reviewed package host list.
pub const PROXY_PRESET_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProxyPreset {
    RustCrates,
    Npm,
    PyPi,
    GitHub,
    DevPackages,
}

impl ProxyPreset {
    pub const fn domains(self) -> &'static [&'static str] {
        match self {
            Self::RustCrates => &["crates.io", "static.crates.io", "index.crates.io"],
            Self::Npm => &["registry.npmjs.org"],
            Self::PyPi => &["pypi.org", "files.pythonhosted.org"],
            Self::GitHub => &[
                "github.com",
                "api.github.com",
                "objects.githubusercontent.com",
            ],
            Self::DevPackages => &[
                "crates.io",
                "static.crates.io",
                "index.crates.io",
                "registry.npmjs.org",
                "pypi.org",
                "files.pythonhosted.org",
                "github.com",
                "api.github.com",
                "objects.githubusercontent.com",
            ],
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum DomainRule {
    Exact(String),
    ImmediateSubdomains(String),
    AllSubdomains(String),
}

impl DomainRule {
    fn parse(pattern: &str) -> Result<Self, ProxyError> {
        if let Some(suffix) = pattern.strip_prefix("**.") {
            return Ok(Self::AllSubdomains(canonical_domain(suffix)?));
        }
        if let Some(suffix) = pattern.strip_prefix("*.") {
            return Ok(Self::ImmediateSubdomains(canonical_domain(suffix)?));
        }
        Ok(Self::Exact(canonical_domain(pattern)?))
    }

    fn matches(&self, domain: &str) -> bool {
        let suffix = match self {
            Self::Exact(name) => return domain == name,
            Self::ImmediateSubdomains(suffix) | Self::AllSubdomains(suffix) => suffix,
        };
        let Some(label_prefix) = domain
            .strip_suffix(suffix)
            .and_then(|value| value.strip_suffix('.'))
        else {
            return false;
        };
        matches!(self, Self::AllSubdomains(_)) || !label_prefix.contains('.')
    }

    fn rendered(&self) -> String {
        match self {
            Self::Exact(domain) => domain.clone(),
            Self::ImmediateSubdomains(domain) => format!("*.{domain}"),
            Self::AllSubdomains(domain) => format!("**.{domain}"),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
struct BoundCredential {
    domain: String,
    authorization: String,
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct EnterpriseUpstream {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) tls: bool,
    pub(super) authorization: Option<String>,
}

#[derive(Clone)]
struct ConfiguredTls(Arc<dyn ProxyTlsConnector>);

impl PartialEq for ConfiguredTls {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ConfiguredTls {}

/// Deny-by-default domain policy and optional trusted host transport settings.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ManagedProxyConfig {
    allow: BTreeSet<DomainRule>,
    deny: BTreeSet<DomainRule>,
    http: BTreeSet<String>,
    credentials: Vec<BoundCredential>,
    dns_servers: Option<Vec<SocketAddr>>,
    upstream_http: Option<EnterpriseUpstream>,
    upstream_https: Option<EnterpriseUpstream>,
    tls_connector: Option<ConfiguredTls>,
}

impl fmt::Debug for ManagedProxyConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ManagedProxyConfig")
            .field("allow", &self.allow)
            .field("deny", &self.deny)
            .field("http", &self.http)
            .field("credential_bindings", &self.credentials.len())
            .field(
                "enterprise_upstream",
                &(self.upstream_http.is_some() || self.upstream_https.is_some()),
            )
            .finish_non_exhaustive()
    }
}

impl ManagedProxyConfig {
    pub fn add_allowed_domain(&mut self, pattern: &str) -> Result<(), ProxyError> {
        self.allow.insert(DomainRule::parse(pattern)?);
        Ok(())
    }

    pub fn add_denied_domain(&mut self, pattern: &str) -> Result<(), ProxyError> {
        self.deny.insert(DomainRule::parse(pattern)?);
        Ok(())
    }

    pub fn add_preset(&mut self, preset: ProxyPreset) {
        self.allow.extend(
            preset
                .domains()
                .iter()
                .map(|domain| DomainRule::Exact((*domain).to_owned())),
        );
    }

    pub fn allowed_domains(&self) -> Vec<String> {
        self.allow.iter().map(DomainRule::rendered).collect()
    }

    pub fn denied_domains(&self) -> Vec<String> {
        self.deny.iter().map(DomainRule::rendered).collect()
    }

    /// Allow plaintext HTTP on port 80 for an exact domain already admitted to
    /// the proxy. This setting cannot override a deny rule.
    pub fn allow_http(&mut self, exact_domain: &str) -> Result<(), ProxyError> {
        self.http.insert(canonical_domain(exact_domain)?);
        Ok(())
    }

    /// Configure host-approved DNS servers. The proxy uses only these numeric
    /// endpoints, queries absolute allowlisted names, and inspects answer chains.
    pub fn set_dns_servers(&mut self, servers: Vec<SocketAddr>) -> Result<(), ProxyError> {
        if servers.is_empty()
            || servers.len() > 3
            || servers.iter().any(|address| {
                address.port() == 0 || address.ip().is_unspecified() || address.ip().is_multicast()
            })
        {
            return Err(ProxyError::Configuration("invalid trusted DNS servers"));
        }
        self.dns_servers = Some(servers);
        Ok(())
    }

    /// Import enterprise proxies from an already approved host environment.
    /// Lowercase variables take precedence. An invalid configured upstream
    /// is reported without a direct fallback.
    pub fn use_enterprise_upstreams_from_env(&mut self) -> Result<(), ProxyError> {
        let http = env_proxy("http_proxy", "HTTP_PROXY")?;
        let https = env_proxy("https_proxy", "HTTPS_PROXY")?;
        self.set_enterprise_upstreams(http.as_deref(), https.as_deref())
    }

    /// Set enterprise proxies from approved host configuration. If only one
    /// is configured it handles both HTTP and HTTPS targets.
    pub fn set_enterprise_upstreams(
        &mut self,
        http: Option<&str>,
        https: Option<&str>,
    ) -> Result<(), ProxyError> {
        let http = http.map(EnterpriseUpstream::parse).transpose()?;
        let https = https.map(EnterpriseUpstream::parse).transpose()?;
        self.upstream_http = http;
        self.upstream_https = https;
        Ok(())
    }

    /// Install the host's certificate-verifying TLS adapter (for enterprise
    /// HTTPS upstreams and explicit HTTPS absolute-form forwarding).
    pub fn set_tls_connector(&mut self, connector: Arc<dyn ProxyTlsConnector>) {
        self.tls_connector = Some(ConfiguredTls(connector));
    }

    /// Add an Authorization value retained solely by the host. This applies
    /// to an exact name after verified origin TLS in explicit HTTPS
    /// absolute-form forwarding. End-to-end CONNECT/SOCKS streams are opaque.
    pub fn bind_authorization(
        &mut self,
        exact_domain: &str,
        authorization: String,
    ) -> Result<(), ProxyError> {
        let domain = canonical_domain(exact_domain)?;
        if authorization.is_empty()
            || authorization.len() > 8192
            || !authorization
                .bytes()
                .all(|byte| matches!(byte, 0x20..=0x7e))
        {
            return Err(ProxyError::Configuration(
                "invalid bound authorization header",
            ));
        }
        if let Some(binding) = self
            .credentials
            .iter_mut()
            .find(|binding| binding.domain == domain)
        {
            binding.authorization = authorization;
        } else {
            self.credentials.push(BoundCredential {
                domain,
                authorization,
            });
        }
        Ok(())
    }

    pub(super) fn validate(&self) -> Result<(), ProxyError> {
        let needs_tls = !self.credentials.is_empty()
            || self
                .upstream_http
                .iter()
                .chain(&self.upstream_https)
                .any(|upstream| upstream.tls);
        if needs_tls && self.tls_connector.is_none() {
            return Err(ProxyError::Configuration("a host TLS verifier is required"));
        }
        Ok(())
    }

    pub(crate) fn is_domain_denied(&self, domain: &str) -> bool {
        self.deny.iter().any(|rule| rule.matches(domain))
    }

    pub(super) fn allowed(&self, domain: &str) -> bool {
        self.allow.iter().any(|rule| rule.matches(domain))
    }

    pub(super) fn http_allowed(&self, domain: &str) -> bool {
        self.http.contains(domain)
    }

    /// Whether a canonical host is admitted and not denied. Invalid domains
    /// (including bare IP literals) are never admitted.
    pub fn allows_domain(&self, domain: &str) -> bool {
        canonical_domain(domain)
            .ok()
            .is_some_and(|name| !self.is_domain_denied(&name) && self.allowed(&name))
    }

    /// Whether plaintext HTTP on port 80 is admitted for this exact domain.
    pub fn allows_http(&self, domain: &str) -> bool {
        canonical_domain(domain)
            .ok()
            .is_some_and(|name| !self.is_domain_denied(&name) && self.http_allowed(&name))
    }

    pub(super) fn dns_servers(&self) -> Option<&[SocketAddr]> {
        self.dns_servers.as_deref()
    }

    pub(super) fn tls_connector(&self) -> Option<&dyn ProxyTlsConnector> {
        self.tls_connector
            .as_ref()
            .map(|connector| connector.0.as_ref())
    }

    pub(super) fn upstream(&self, target_tls: bool) -> Option<&EnterpriseUpstream> {
        let http = self.upstream_http.as_ref();
        let https = self.upstream_https.as_ref();
        if target_tls {
            https.or(http)
        } else {
            http.or(https)
        }
    }

    pub(super) fn authorization(&self, domain: &str) -> Option<&str> {
        self.credentials
            .iter()
            .find(|binding| binding.domain == domain)
            .map(|binding| binding.authorization.as_str())
    }
}

fn env_proxy(lower: &str, upper: &str) -> Result<Option<String>, ProxyError> {
    std::env::var_os(lower)
        .or_else(|| std::env::var_os(upper))
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .into_string()
                .map_err(|_| ProxyError::Configuration("invalid enterprise proxy variable"))
        })
        .transpose()
}

impl EnterpriseUpstream {
    fn parse(value: &str) -> Result<Self, ProxyError> {
        const INVALID: ProxyError = ProxyError::Configuration("invalid enterprise proxy URL");
        let (scheme, authority) = value.split_once("://").ok_or(INVALID)?;
        let tls = match scheme.to_ascii_lowercase().as_str() {
            "http" => false,
            "https" => true,
            _ => return Err(INVALID),
        };
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        if authority.contains(['/', '?', '#', '\\']) {
            return Err(INVALID);
        }

        let (userinfo, authority) = match authority.rsplit_once('@') {
            Some((userinfo, authority)) if !userinfo.contains('@') => (Some(userinfo), authority),
            Some(_) => return Err(INVALID),
            None => (None, authority),
        };
        let (host, port) = split_authority(authority).ok_or(INVALID)?;
        let host = if let Ok(ip) = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
        {
            ip.to_string()
        } else {
            upstream_host(host).map_err(|_| INVALID)?
        };
        let port = port.unwrap_or(if tls { 443 } else { 80 });
        if port == 0 {
            return Err(INVALID);
        }
        let authorization = userinfo.map(basic_authorization).transpose()?;
        Ok(Self {
            host,
            port,
            tls,
            authorization,
        })
    }
}

pub(super) fn split_authority(value: &str) -> Option<(&str, Option<u16>)> {
    if value.starts_with('[') {
        let (host, suffix) = value.split_at(value.find(']')? + 1);
        if suffix.is_empty() {
            return Some((host, None));
        }
        return Some((host, Some(parse_port(suffix.strip_prefix(':')?)?)));
    }
    match value.split_once(':') {
        Some((host, port)) => Some((host, Some(parse_port(port)?))),
        None => Some((value, None)),
    }
}

fn parse_port(value: &str) -> Option<u16> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn basic_authorization(userinfo: &str) -> Result<String, ProxyError> {
    const INVALID: ProxyError = ProxyError::Configuration("invalid enterprise proxy credentials");
    let (username, password) = userinfo.split_once(':').ok_or(INVALID)?;
    let mut username = percent_decoded(username).ok_or(INVALID)?;
    if username.is_empty() || username.contains(&b':') {
        return Err(INVALID);
    }
    username.push(b':');
    username.extend(percent_decoded(password).ok_or(INVALID)?);
    if username.len() > 4096 || username.iter().any(u8::is_ascii_control) {
        return Err(INVALID);
    }
    let mut result = String::from("Basic ");
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in username.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        for (index, code) in [
            first >> 2,
            (first << 4 | second >> 4) & 63,
            (second << 2 | third >> 6) & 63,
            third & 63,
        ]
        .into_iter()
        .enumerate()
        {
            result.push(if index > chunk.len() {
                '='
            } else {
                char::from(alphabet[usize::from(code)])
            });
        }
    }
    Ok(result)
}

fn percent_decoded(value: &str) -> Option<Vec<u8>> {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    Some(decoded)
}

pub(crate) fn canonical_domain(value: &str) -> Result<String, ProxyError> {
    const INVALID: ProxyError = ProxyError::Configuration("invalid DNS domain");
    let name = normalized_dns_name(value).ok_or(INVALID)?;
    let (_, last_label) = name.rsplit_once('.').ok_or(INVALID)?;
    if !last_label.bytes().any(|byte| byte.is_ascii_alphabetic()) || name.parse::<IpAddr>().is_ok()
    {
        return Err(INVALID);
    }
    Ok(name)
}

fn upstream_host(value: &str) -> Result<String, ProxyError> {
    normalized_dns_name(value).ok_or(ProxyError::Configuration("invalid enterprise proxy host"))
}

fn normalized_dns_name(value: &str) -> Option<String> {
    if value.len() > 1024
        || value.bytes().any(|byte| {
            byte.is_ascii() && !byte.is_ascii_alphanumeric() && !matches!(byte, b'-' | b'.')
        })
    {
        return None;
    }
    let ascii = if value.is_ascii() {
        value.to_owned()
    } else {
        idna_ascii(value)?
    };
    let ascii = ascii.strip_suffix('.').unwrap_or(ascii.as_str());
    if ascii.len() > 253
        || !ascii.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return None;
    }
    Some(ascii.to_ascii_lowercase())
}

// Linux proxy support can use the host IDNA implementation without linking it
// into other targets. International input fails closed when it is unavailable.
#[cfg(target_os = "linux")]
fn idna_ascii(value: &str) -> Option<String> {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};

    type Lookup = unsafe extern "C" fn(*const c_char, *mut *mut c_char, c_int) -> c_int;
    type Free = unsafe extern "C" fn(*mut c_void);
    const NONTRANSITIONAL: c_int = 8;
    const USE_STD3_ASCII_RULES: c_int = 32;
    let input = CString::new(value).ok()?;
    // SAFETY: The symbols use the libidn2 C ABI. The result is copied before
    // passing the allocated string to idn2_free and closing the library.
    unsafe {
        let library = libc::dlopen(c"libidn2.so.0".as_ptr(), libc::RTLD_LOCAL | libc::RTLD_NOW);
        if library.is_null() {
            return None;
        }
        let lookup = libc::dlsym(library, c"idn2_lookup_u8".as_ptr());
        let free = libc::dlsym(library, c"idn2_free".as_ptr());
        let result = if lookup.is_null() || free.is_null() {
            None
        } else {
            let lookup = std::mem::transmute::<*mut c_void, Lookup>(lookup);
            let free = std::mem::transmute::<*mut c_void, Free>(free);
            let mut output = std::ptr::null_mut();
            let status = lookup(
                input.as_ptr(),
                &mut output,
                NONTRANSITIONAL | USE_STD3_ASCII_RULES,
            );
            if status == 0 && !output.is_null() {
                let result = CStr::from_ptr(output).to_str().ok().map(str::to_owned);
                free(output.cast());
                result
            } else {
                None
            }
        };
        libc::dlclose(library);
        result
    }
}

#[cfg(not(target_os = "linux"))]
fn idna_ascii(_: &str) -> Option<String> {
    None
}
