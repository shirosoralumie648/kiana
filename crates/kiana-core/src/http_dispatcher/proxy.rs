//! Proxy URL parsing, credential redaction, NO_PROXY matching, and active-proxy attribution.

use reqwest::{ClientBuilder, Proxy, Url};

use super::{HttpDispatcherError, HttpDispatcherErrorCode, ProxyEnv};

const EXPECTED_PROXY_FORMAT: &str =
    "Expected http://, https://, socks5://, or socks5h:// (e.g. http://127.0.0.1:7890).";

/// Default port for `socks5://`, `socks5h://`, and `socks://` proxy URLs when omitted.
const SOCKS_DEFAULT_PORT: u16 = 1080;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ProxySetting {
    pub(super) source: &'static str,
    pub(super) value: String,
}

/// Redacted metadata for the proxy handling an outbound URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveProxyInfo {
    pub(crate) endpoint: String,
    pub(crate) source: &'static str,
}

impl ActiveProxyInfo {
    pub(crate) fn via_proxy_suffix(&self) -> String {
        let check = match self.source {
            "HTTP_PROXY" | "HTTPS_PROXY" => "HTTP_PROXY/HTTPS_PROXY".to_owned(),
            "http_proxy" | "https_proxy" => format!("{} (HTTP_PROXY/HTTPS_PROXY)", self.source),
            other => format!("{other} / HTTP_PROXY/HTTPS_PROXY"),
        };
        format!("via proxy {} (check {check})", self.endpoint)
    }
}

#[derive(Clone)]
struct ParsedProxy {
    source: &'static str,
    url: Url,
    endpoint: String,
}

#[derive(Clone)]
pub(crate) struct ResolvedProxy {
    http: Option<ParsedProxy>,
    https: Option<ParsedProxy>,
    no_proxy: NoProxyPolicy,
}

impl ResolvedProxy {
    pub(super) fn parse(proxy: &ProxyEnv) -> Result<Self, HttpDispatcherError> {
        let http = proxy.http.as_ref().map(parse_proxy_setting).transpose()?;
        let https = proxy.https.as_ref().map(parse_proxy_setting).transpose()?;
        let no_proxy = NoProxyPolicy::parse(&proxy.no_proxy);
        Ok(Self {
            http,
            https,
            no_proxy,
        })
    }

    pub(super) fn apply_to(&self, builder: ClientBuilder) -> ClientBuilder {
        if self.http.is_none() && self.https.is_none() {
            return builder.no_proxy();
        }
        let http_proxy_url = self.http.as_ref().map(|entry| entry.url.clone());
        let https_proxy_url = self.https.as_ref().map(|entry| entry.url.clone());
        let no_proxy = self.no_proxy.clone();
        builder.proxy(Proxy::custom(move |url| {
            let proxy = match url.scheme() {
                "https" => https_proxy_url.as_ref(),
                "http" => http_proxy_url.as_ref(),
                _ => None,
            }?;
            let hostname = normalize_request_hostname(url.host_str()?);
            let port = url.port_or_known_default().unwrap_or(0);
            no_proxy
                .should_proxy(&hostname, port)
                .then(|| proxy.clone())
        }))
    }

    pub(crate) fn active_for_url(&self, url: &Url) -> Option<ActiveProxyInfo> {
        let proxy = match url.scheme() {
            "https" => self.https.as_ref(),
            "http" => self.http.as_ref(),
            _ => None,
        }?;
        let hostname = normalize_request_hostname(url.host_str()?);
        let port = url.port_or_known_default().unwrap_or(0);
        self.no_proxy
            .should_proxy(&hostname, port)
            .then(|| ActiveProxyInfo {
                endpoint: proxy.endpoint.clone(),
                source: proxy.source,
            })
    }
}

fn parse_proxy_setting(setting: &ProxySetting) -> Result<ParsedProxy, HttpDispatcherError> {
    let url = parse_proxy_url(setting.source, &setting.value)?;
    let endpoint = format_proxy_endpoint(&url);
    Ok(ParsedProxy {
        source: setting.source,
        url,
        endpoint,
    })
}

/// Redact credentials (username/password) from a proxy URL or raw authority string so secrets
/// never leak into validation errors or diagnostics.
pub fn redact_proxy_url(raw: &str) -> String {
    let (prefix, rest) = match raw.split_once("://") {
        Some((scheme, rest)) if valid_scheme(scheme) => (&raw[..scheme.len() + 3], rest),
        _ => ("", raw),
    };
    // A malformed userinfo field can contain unescaped URL delimiters. Err toward removing
    // more of the input when there is no reliable authority boundary.
    let Some(at) = rest.rfind('@') else {
        return raw.to_owned();
    };
    format!("{prefix}[REDACTED]@{}", &rest[at + 1..])
}

fn valid_scheme(scheme: &str) -> bool {
    scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

pub(super) fn format_proxy_endpoint(url: &Url) -> String {
    let host = url.host_str().unwrap_or("<unknown>");
    match url.port_or_known_default() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Parse and validate a proxy URL from `source` (`HTTP_PROXY`, `HTTPS_PROXY`, `http_proxy`,
/// `https_proxy`, or `http.proxy`).
///
/// Accepts `http://`, `https://`, `socks5://`, `socks5h://`, and `socks://`. SOCKS5 schemes are
/// normalized to `socks5h://` (remote DNS resolution) with default port 1080 when omitted.
pub(super) fn parse_proxy_url(source: &str, value: &str) -> Result<Url, HttpDispatcherError> {
    let value = kiana_json::js_trim(value);
    let redacted = redact_proxy_url(value);
    let invalid_url = |reason: &str| {
        HttpDispatcherError::with_code(
            HttpDispatcherErrorCode::InvalidProxyUrl,
            format!("Invalid {source} ({redacted:?}): {reason}. {EXPECTED_PROXY_FORMAT}"),
        )
    };
    let invalid_protocol = |scheme: &str| {
        HttpDispatcherError::with_code(
            HttpDispatcherErrorCode::InvalidProxyProtocol,
            format!(
                "Invalid {source} ({redacted:?}): unsupported protocol \"{scheme}://\". {EXPECTED_PROXY_FORMAT}"
            ),
        )
    };

    let Some((_, authority)) = value
        .split_once("://")
        .filter(|(scheme, _)| valid_scheme(scheme))
    else {
        return Err(invalid_url("missing scheme"));
    };
    if authority.is_empty() || authority.starts_with(['/', '\\', '?', '#']) {
        return Err(invalid_url("missing host"));
    }
    let mut url = match Url::parse(value) {
        Ok(url) => url,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            return Err(invalid_url("missing scheme"));
        }
        Err(url::ParseError::EmptyHost) => return Err(invalid_url("missing host")),
        Err(url::ParseError::InvalidPort) => return Err(invalid_url("invalid port")),
        Err(error) => return Err(invalid_url(&error.to_string())),
    };

    match url.scheme() {
        "http" | "https" => {
            if url.host_str().is_none_or(str::is_empty) {
                return Err(invalid_url("missing host"));
            }
        }
        "socks5" | "socks5h" | "socks" => {
            let host = url
                .host_str()
                .filter(|host| !host.is_empty())
                .ok_or_else(|| invalid_url("missing host"))?;
            let host = url::Host::parse(host)
                .map_err(|_| invalid_url("invalid host"))?
                .to_string();
            url.set_host(Some(&host))
                .map_err(|_| invalid_url("invalid host"))?;
            url.set_scheme("socks5h")
                .map_err(|_| invalid_url("invalid scheme"))?;
            if url.port().is_none() {
                url.set_port(Some(SOCKS_DEFAULT_PORT))
                    .map_err(|_| invalid_url("invalid port"))?;
            }
        }
        scheme => return Err(invalid_protocol(scheme)),
    }

    // A proxy URL identifies an endpoint. The connector only uses its authority and scheme.
    if !url.path().is_empty() {
        url.set_path("/");
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// Parsed `NO_PROXY` / `no_proxy` bypass rules.
#[derive(Clone)]
pub(super) struct NoProxyPolicy {
    raw: String,
    pub(super) entries: Vec<NoProxyEntry>,
}

#[derive(Clone)]
pub(super) struct NoProxyEntry {
    pub(super) hostname: String,
    pub(super) port: u64,
}

impl NoProxyPolicy {
    pub(super) fn parse(raw: &str) -> Self {
        let entries = raw
            .split(|character: char| character == ',' || is_js_regex_whitespace(character))
            .filter(|entry| !entry.is_empty())
            .map(parse_no_proxy_entry)
            .collect();
        Self {
            raw: raw.to_string(),
            entries,
        }
    }

    pub(super) fn should_proxy(&self, hostname: &str, port: u16) -> bool {
        if self.entries.is_empty() {
            return true;
        }
        if self.raw == "*" {
            return false;
        }
        for entry in &self.entries {
            if entry.port != 0 && entry.port != u64::from(port) {
                continue;
            }
            if hostname == entry.hostname {
                return false;
            }
            if hostname.len() > entry.hostname.len()
                && hostname.ends_with(&format!(".{}", entry.hostname))
            {
                return false;
            }
        }
        true
    }
}

fn is_js_regex_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000D}'
            | ' '
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn parse_no_proxy_entry(entry: &str) -> NoProxyEntry {
    let parsed = parse_bracketed_ipv6_with_port(entry).or_else(|| {
        let unbracketed = strip_brackets(entry);
        if unbracketed.matches(':').count() == 1 {
            parse_host_port(unbracketed)
        } else {
            None
        }
    });
    let (hostname, port) = match parsed {
        Some((hostname, port)) => (hostname, port),
        None => {
            let unbracketed = strip_brackets(entry);
            (unbracketed.to_string(), 0)
        }
    };
    NoProxyEntry {
        hostname: normalize_no_proxy_hostname(&hostname),
        port,
    }
}

fn parse_bracketed_ipv6_with_port(entry: &str) -> Option<(String, u64)> {
    if !entry.starts_with('[') {
        return None;
    }
    let close = entry.rfind("]:")?;
    let hostname = &entry[1..close];
    let port = &entry[close + 2..];
    if hostname.is_empty() || port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((hostname.to_string(), parse_no_proxy_port(port)))
}

fn strip_brackets(entry: &str) -> &str {
    if entry.len() >= 2 && entry.starts_with('[') && entry.ends_with(']') {
        let inner = &entry[1..entry.len() - 1];
        if !inner.is_empty() {
            return inner;
        }
    }
    entry
}

fn parse_host_port(value: &str) -> Option<(String, u64)> {
    let (hostname, port) = value.split_once(':')?;
    if hostname.is_empty() || port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((hostname.to_string(), parse_no_proxy_port(port)))
}

fn parse_no_proxy_port(digits: &str) -> u64 {
    digits.parse::<u64>().unwrap_or(u64::MAX)
}

fn normalize_no_proxy_hostname(hostname: &str) -> String {
    let hostname = hostname
        .strip_prefix("*.")
        .or_else(|| hostname.strip_prefix('.'))
        .unwrap_or(hostname);
    let hostname = if hostname.len() > 1 && hostname.ends_with('.') {
        &hostname[..hostname.len() - 1]
    } else {
        hostname
    };
    hostname.to_lowercase()
}

pub(super) fn normalize_request_hostname(hostname: &str) -> String {
    let hostname = hostname
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(hostname);
    let hostname = if hostname.len() > 1 && hostname.ends_with('.') {
        &hostname[..hostname.len() - 1]
    } else {
        hostname
    };
    hostname.to_lowercase()
}
