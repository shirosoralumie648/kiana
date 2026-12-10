use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use reqwest::{Client, NoProxy, Proxy};
use url::{Host, Origin, Url};

use super::{DEFAULT_MAX_REDIRECTS, McpTransportError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AddressClass {
    Public,
    Loopback,
    Private,
    Blocked,
}

impl AddressClass {
    fn of_ip(ip: IpAddr) -> Self {
        match ip {
            IpAddr::V4(ip) => {
                let [first, second, _, _] = ip.octets();
                if ip.is_loopback() {
                    Self::Loopback
                } else if ip.octets() == [100, 100, 100, 200] {
                    Self::Blocked
                } else if ip.is_private() || (first == 100 && (64..=127).contains(&second)) {
                    Self::Private
                } else if ip.is_link_local()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_broadcast()
                    || first == 0
                    || first >= 240
                    || (first == 198 && matches!(second, 18 | 19))
                {
                    Self::Blocked
                } else {
                    Self::Public
                }
            }
            IpAddr::V6(ip) => {
                let segments = ip.segments();
                if ip.is_loopback() {
                    Self::Loopback
                } else if ip.is_unicast_link_local()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || segments[..2] == [0x2001, 0]
                    || segments[..3] == [0x64, 0xff9b, 1]
                    || segments == [0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254]
                {
                    Self::Blocked
                } else if let Some(ip) = embedded_ipv4(ip) {
                    Self::of_ip(ip.into())
                } else if ip.is_unique_local() {
                    Self::Private
                } else {
                    Self::Public
                }
            }
        }
    }

    fn of_url(url: &Url) -> Self {
        match url.host() {
            Some(Host::Ipv4(ip)) => Self::of_ip(ip.into()),
            Some(Host::Ipv6(ip)) => Self::of_ip(ip.into()),
            Some(Host::Domain(host)) => Self::of_domain(host),
            None => Self::Blocked,
        }
    }

    fn of_domain(host: &str) -> Self {
        let host = normalize_host(host);
        if let Ok(ip) = host.parse() {
            return Self::of_ip(ip);
        }
        match host.as_str() {
            "localhost" => Self::Loopback,
            "metadata"
            | "metadata.google.internal"
            | "metadata.goog"
            | "metadata.azure.internal"
            | "instance-data"
            | "instance-data.ec2.internal" => Self::Blocked,
            _ if host.ends_with(".localhost") => Self::Loopback,
            _ => Self::Public,
        }
    }

    fn allows(self, target: Self) -> bool {
        self != Self::Blocked && (target == Self::Public || target == self)
    }
}

fn embedded_ipv4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    match ip.segments() {
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] | [0x2002, high, low, ..] => {
            Some(Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)))
        }
        _ => ip.to_ipv4(),
    }
}

fn normalize_host(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

pub(crate) fn validate_remote_target(source: &Url, target: &Url) -> Result<(), &'static str> {
    validate_endpoint(source, target)?;
    if !AddressClass::of_url(source).allows(AddressClass::of_url(target)) {
        return Err("remote endpoint targets a restricted address");
    }
    Ok(())
}

pub(crate) fn validate_endpoint(source: &Url, target: &Url) -> Result<(), &'static str> {
    if !matches!(target.scheme(), "http" | "https") {
        return Err("remote endpoint must use HTTP or HTTPS");
    }
    if source.scheme() == "https" && target.scheme() == "http" {
        return Err("refusing to follow an HTTPS-to-HTTP endpoint");
    }
    if !target.username().is_empty() || target.password().is_some() {
        return Err("remote endpoint must not include URL credentials");
    }
    if AddressClass::of_url(source) == AddressClass::Blocked
        || AddressClass::of_url(target) == AddressClass::Blocked
    {
        return Err("remote endpoint targets a restricted address");
    }
    Ok(())
}

pub(super) fn validate_metadata_origin(origin: &Url) -> Result<(), &'static str> {
    validate_remote_target(origin, origin)?;
    if AddressClass::of_url(origin) != AddressClass::Public {
        return Err("OAuth metadata redirect origins must be public addresses");
    }
    Ok(())
}

pub(super) fn validate_redirect(
    previous: &[Url],
    next: &Url,
    metadata_origins: &[Origin],
) -> Result<(), &'static str> {
    if previous.len() >= DEFAULT_MAX_REDIRECTS {
        return Err("too many redirects");
    }
    if !matches!(next.scheme(), "http" | "https") {
        return Err("redirect target must use http or https");
    }
    if let Some(first) = previous.first() {
        validate_remote_target(first, next)?;
        if first.origin() != next.origin()
            && (first.scheme() != "https"
                || next.scheme() != "https"
                || AddressClass::of_url(next) != AddressClass::Public
                || !metadata_origins.contains(&next.origin()))
        {
            return Err(
                "cross-origin redirects require an allowlisted public HTTPS OAuth metadata origin",
            );
        }
    }
    Ok(())
}

pub(super) async fn classify_target(
    source: Option<&Url>,
    target: &Url,
) -> Result<AddressClass, McpTransportError> {
    classify_target_with(source, target, &lookup).await
}

async fn classify_target_with(
    source: Option<&Url>,
    target: &Url,
    resolve: &impl AsyncFn(&str) -> io::Result<Vec<SocketAddr>>,
) -> Result<AddressClass, McpTransportError> {
    validate_endpoint(source.unwrap_or(target), target).map_err(McpTransportError::network)?;
    let target_class = resolve_class(target, source.is_none(), resolve).await?;
    if let Some(source) = source {
        let source_class = if source.host() == target.host() {
            target_class
        } else {
            resolve_class(source, true, resolve).await?
        };
        if !source_class.allows(target_class) {
            return Err(McpTransportError::network(
                "remote endpoint targets a restricted address",
            ));
        }
    }
    Ok(target_class)
}

async fn resolve_class(
    url: &Url,
    allow_proxy_resolution: bool,
    resolve: &impl AsyncFn(&str) -> io::Result<Vec<SocketAddr>>,
) -> Result<AddressClass, McpTransportError> {
    let lexical = AddressClass::of_url(url);
    let Some(Host::Domain(host)) = url.host() else {
        return Ok(lexical);
    };
    if lexical == AddressClass::Loopback {
        return Ok(lexical);
    }
    let addresses = match resolve(host).await {
        Ok(addresses) => addresses,
        // An explicitly configured endpoint can be resolved by an environment proxy.
        Err(_) if allow_proxy_resolution => return Ok(AddressClass::Public),
        Err(error) => return Err(McpTransportError::network(error.to_string())),
    };
    let class = address_class(&addresses).map_err(McpTransportError::network)?;
    matches!(class, AddressClass::Public | AddressClass::Private)
        .then_some(class)
        .ok_or_else(|| {
            McpTransportError::network("remote endpoint targets a restricted DNS address")
        })
}

fn address_class(addresses: &[SocketAddr]) -> Result<AddressClass, &'static str> {
    let Some(first) = addresses.first() else {
        return Err("DNS returned no remote endpoint address");
    };
    let class = AddressClass::of_ip(first.ip());
    if addresses
        .iter()
        .all(|address| AddressClass::of_ip(address.ip()) == class)
    {
        Ok(class)
    } else {
        Err("DNS returned incompatible remote endpoint address classes")
    }
}

async fn lookup(host: &str) -> io::Result<Vec<SocketAddr>> {
    Ok(tokio::net::lookup_host((host, 0)).await?.collect())
}

struct CheckedResolver {
    target_class: AddressClass,
    proxy_hosts: Arc<[String]>,
}

impl reqwest::dns::Resolve for CheckedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let target_class = self.target_class;
        let host = normalize_host(name.as_str());
        let proxy = self.proxy_hosts.contains(&host);
        Box::pin(async move {
            let name = if host == "localhost" {
                &host
            } else {
                name.as_str()
            };
            let addresses = lookup(name).await?;
            let class = address_class(&addresses).map_err(io::Error::other)?;
            if class != AddressClass::Blocked && (class == target_class || proxy) {
                Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
            } else {
                Err(io::Error::other("restricted DNS address").into())
            }
        })
    }
}

#[derive(Default)]
struct EnvironmentProxies {
    proxies: Vec<Proxy>,
    hosts: Vec<String>,
}

impl EnvironmentProxies {
    fn read(var: impl Fn(&str) -> Option<String>) -> Self {
        let mut environment = Self::default();
        if var("REQUEST_METHOD").is_some() {
            return environment;
        }
        let read = |upper, lower| var(upper).or_else(|| var(lower));
        let no_proxy = read("NO_PROXY", "no_proxy").and_then(|value| NoProxy::from_string(&value));
        let http = read("HTTP_PROXY", "http_proxy");
        let https = read("HTTPS_PROXY", "https_proxy");
        let all = read("ALL_PROXY", "all_proxy");
        environment.add(http.as_deref(), Proxy::http, &no_proxy);
        environment.add(https.as_deref(), Proxy::https, &no_proxy);
        environment.add(all.as_deref(), Proxy::all, &no_proxy);
        environment
    }

    fn add(
        &mut self,
        value: Option<&str>,
        make_proxy: impl FnOnce(Url) -> reqwest::Result<Proxy>,
        no_proxy: &Option<NoProxy>,
    ) {
        let Some(url) = value.and_then(proxy_url) else {
            return;
        };
        let host = url.host_str().map(normalize_host);
        if let Ok(proxy) = make_proxy(url) {
            self.hosts.extend(host);
            self.proxies.push(proxy.no_proxy(no_proxy.clone()));
        }
    }
}

fn proxy_url(value: &str) -> Option<Url> {
    let value = value.trim();
    let url = if value.contains("://") {
        Url::parse(value).ok()?
    } else {
        Url::parse(&format!("http://{value}")).ok()?
    };
    (AddressClass::of_url(&url) != AddressClass::Blocked).then_some(url)
}

fn build_client(
    target_class: AddressClass,
    environment: &EnvironmentProxies,
    metadata_origins: Vec<Origin>,
) -> Client {
    let mut builder = Client::builder().no_proxy().referer(false);
    let mut proxy_hosts: Arc<[String]> = Arc::from([]);
    // Loopback is always local, including OAuth callback-style development setups.
    if target_class != AddressClass::Loopback {
        for proxy in &environment.proxies {
            builder = builder.proxy(proxy.clone());
        }
        proxy_hosts = Arc::from(environment.hosts.clone());
    }
    builder
        .dns_resolver(Arc::new(CheckedResolver {
            target_class,
            proxy_hosts,
        }))
        .redirect(reqwest::redirect::Policy::custom(
            move |attempt| match validate_redirect(
                attempt.previous(),
                attempt.url(),
                &metadata_origins,
            ) {
                Ok(()) => attempt.follow(),
                Err(reason) => {
                    let origin = attempt.url().origin().ascii_serialization();
                    attempt.error(format!(
                        "MCP HTTP redirect to {origin} was rejected: {reason}"
                    ))
                }
            },
        ))
        .build()
        .expect("initialize MCP HTTP client")
}

#[derive(Clone, Debug)]
pub(super) struct ScopedClients {
    pub(super) private: Client,
    pub(super) loopback: Client,
    pub(super) oauth_metadata: Option<Client>,
}

impl ScopedClients {
    pub(super) fn build(metadata_origins: Vec<Origin>) -> (Client, Self) {
        let environment = EnvironmentProxies::read(|name| std::env::var(name).ok());
        let public = build_client(AddressClass::Public, &environment, Vec::new());
        let private = build_client(AddressClass::Private, &environment, Vec::new());
        let loopback = build_client(AddressClass::Loopback, &environment, Vec::new());
        let oauth_metadata = (!metadata_origins.is_empty())
            .then(|| build_client(AddressClass::Public, &environment, metadata_origins));
        (
            public,
            Self {
                private,
                loopback,
                oauth_metadata,
            },
        )
    }
}

#[cfg(test)]
mod tests;
