use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use kiana_ai::http::{
    BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, SharedHttpClient,
    reqwest_client::ReqwestHttpClient,
};
use kiana_ext_api::{ExtensionCapabilities, ExtensionCapability, check_capability};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

fn denied() -> io::Error {
    io::Error::new(
        ErrorKind::PermissionDenied,
        "extension network destination denied",
    )
}

fn metadata_host(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    [
        "metadata.google.internal",
        "metadata.goog",
        "metadata.azure.internal",
        "instance-data",
    ]
    .into_iter()
    .any(|name| host.eq_ignore_ascii_case(name))
}

fn metadata_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => matches!(
            ip.octets(),
            [169, 254, 169, 254] | [169, 254, 170, 2] | [100, 100, 100, 200]
        ),
        IpAddr::V6(ip) => ip == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254),
    }
}

fn restricted_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_documentation()
                || a == 0
                || a >= 240
                || (a == 100 && (64..=127).contains(&b))
                || (a == 198 && (b == 18 || b == 19))
                || matches!((a, b, c), (192, 0, 0) | (192, 88, 99))
        }
        IpAddr::V6(ip) => {
            // Some transition routes in global unicast space can reach embedded
            // addresses. A hostname grant must not implicitly authorize them.
            let [first, second, ..] = ip.segments();
            first & 0xe000 != 0x2000
                || first == 0x2002
                || (first == 0x2001 && (second < 0x0200 || second == 0x0db8))
                || (first == 0x3fff && second <= 0x0fff)
        }
    }
}

pub(super) fn check_host(
    capabilities: &ExtensionCapabilities,
    trusted_compatibility: bool,
    host: &str,
) -> io::Result<()> {
    let host = host
        .strip_prefix('[')
        .and_then(|ip| ip.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty()
        || metadata_host(host)
        || host.parse().is_ok_and(metadata_ip)
        || (!trusted_compatibility
            && check_capability(capabilities, ExtensionCapability::NetworkHost(host)).is_err())
    {
        return Err(denied());
    }
    Ok(())
}

pub(crate) fn check_url(
    capabilities: &ExtensionCapabilities,
    trusted_compatibility: bool,
    url: &url::Url,
) -> io::Result<()> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(denied());
    }
    check_host(
        capabilities,
        trusted_compatibility,
        url.host_str().ok_or_else(denied)?,
    )
}

pub(super) async fn addresses(
    capabilities: &ExtensionCapabilities,
    trusted_compatibility: bool,
    host: &str,
    port: u16,
) -> io::Result<Vec<SocketAddr>> {
    check_host(capabilities, trusted_compatibility, host)?;
    let host = host
        .strip_prefix('[')
        .and_then(|ip| ip.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = host.parse() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let addresses: Vec<_> = tokio::net::lookup_host((host, port))
        .await?
        .filter(|address| {
            let ip = address.ip();
            !metadata_ip(ip)
                && (trusted_compatibility
                    || !restricted_ip(ip)
                    || check_capability(
                        capabilities,
                        ExtensionCapability::NetworkHost(&ip.to_string()),
                    )
                    .is_ok())
        })
        .collect();
    if addresses.is_empty() {
        return Err(denied());
    }
    Ok(addresses)
}

struct CheckedResolver {
    capabilities: Arc<ExtensionCapabilities>,
    trusted_compatibility: bool,
}

impl Resolve for CheckedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let capabilities = Arc::clone(&self.capabilities);
        let trusted_compatibility = self.trusted_compatibility;
        Box::pin(async move {
            let addrs = addresses(&capabilities, trusted_compatibility, name.as_str(), 0).await?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

pub(crate) fn client_builder(
    capabilities: Arc<ExtensionCapabilities>,
    trusted_compatibility: bool,
) -> reqwest::ClientBuilder {
    policy_client_builder(capabilities, trusted_compatibility)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
}

fn policy_client_builder(
    capabilities: Arc<ExtensionCapabilities>,
    trusted_compatibility: bool,
) -> reqwest::ClientBuilder {
    let redirect_capabilities = Arc::clone(&capabilities);
    reqwest::Client::builder()
        .no_proxy()
        .dns_resolver(Arc::new(CheckedResolver {
            capabilities,
            trusted_compatibility,
        }))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("too many extension HTTP redirects");
            }
            match check_url(&redirect_capabilities, trusted_compatibility, attempt.url()) {
                Ok(()) => attempt.follow(),
                Err(error) => attempt.error(error),
            }
        }))
}

/// Provider endpoints can change after the model's URL has been checked.
pub(crate) fn provider_client(
    capabilities: Arc<ExtensionCapabilities>,
    trusted_compatibility: bool,
) -> Result<SharedHttpClient, reqwest::Error> {
    let client = policy_client_builder(Arc::clone(&capabilities), trusted_compatibility)
        .no_gzip()
        .no_deflate()
        .no_brotli()
        .no_zstd()
        .build()?;
    Ok(Arc::new(ProviderHttpClient {
        capabilities,
        trusted_compatibility,
        client: ReqwestHttpClient::from_client(client),
    }))
}

struct ProviderHttpClient {
    capabilities: Arc<ExtensionCapabilities>,
    trusted_compatibility: bool,
    client: ReqwestHttpClient,
}

impl HttpClient for ProviderHttpClient {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            let url = url::Url::parse(&request.url)
                .map_err(|_| HttpError::new("invalid provider request URL"))?;
            check_url(&self.capabilities, self.trusted_compatibility, &url)
                .map_err(|error| HttpError::new(error.to_string()))?;
            self.client.execute(request, signal).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn provider_transport_checks_the_actual_request_url() {
        let capabilities = Arc::new(ExtensionCapabilities {
            allowed_hosts: vec!["allowed.example".to_owned()],
            ..ExtensionCapabilities::default()
        });
        let client = provider_client(capabilities, false).unwrap();
        let result = client
            .execute(
                HttpRequest {
                    method: "GET".to_owned(),
                    url: "https://ungranted.example/status".to_owned(),
                    ..HttpRequest::default()
                },
                None,
            )
            .await;
        let Err(error) = result else {
            panic!("the provider transport accepted an ungranted destination");
        };
        assert_eq!(error.message, "extension network destination denied");
    }

    #[test]
    fn implicit_dns_targets_exclude_private_and_transition_addresses() {
        for address in [
            "127.0.0.1",
            "100.64.0.1",
            "192.0.2.1",
            "::ffff:10.0.0.1",
            "fd00::1",
            "64:ff9b::a00:1",
            "2001::1",
            "2002:0a00:1::1",
        ] {
            assert!(restricted_ip(address.parse().unwrap()), "{address}");
        }
        for address in ["8.8.8.8", "2606:4700::1111"] {
            assert!(!restricted_ip(address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn metadata_literals_are_denied_even_with_host_grants() {
        let capabilities = ExtensionCapabilities {
            allowed_hosts: vec![
                "169.254.169.254".into(),
                "::ffff:169.254.169.254".into(),
                "fd00:ec2::254".into(),
                "metadata.google.internal".into(),
                "100.100.100.200".into(),
                "169.254.170.2".into(),
                "::ffff:169.254.170.2".into(),
                "metadata.goog".into(),
                "metadata.azure.internal".into(),
                "instance-data".into(),
                "METADATA.GOOG.".into(),
            ],
            ..Default::default()
        };
        for host in &capabilities.allowed_hosts {
            for trusted_compatibility in [false, true] {
                assert_eq!(
                    check_host(&capabilities, trusted_compatibility, host)
                        .unwrap_err()
                        .kind(),
                    ErrorKind::PermissionDenied,
                    "{host}"
                );
            }
        }
    }
}
