//! Host side of the managed proxy. The caller supplies a stream from the
//! sandbox's isolated loopback listener and owns the transport's lifetime.

mod config;
mod dns;
mod http;
mod package_tools;
mod socks;
mod tls_hello;

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::timeout;

use crate::network_policy::{DestinationGroup, NetworkPolicy, classify_destination};

pub(crate) use config::canonical_domain;
pub use config::{
    BoxProxyStream, ManagedProxyConfig, PROXY_PRESET_VERSION, ProxyPreset, ProxyStream,
    ProxyTlsConnector,
};
pub use package_tools::package_tools;

const MAX_CONNECTIONS: usize = 32;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(600);

/// Host-generated decision, suitable for attributing a denial to this launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProxyDenial {
    /// Validated, canonical request domain when available.
    pub domain: Option<String>,
    pub port: Option<u16>,
    pub reason: ProxyDenialReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProxyDenialReason {
    NotAllowed,
    ExplicitlyDenied,
    IneligibleDestination,
    BlockedProtocol,
}

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("managed proxy policy rejected the request ({0:?})")]
    Denied(ProxyDenial),
    #[error("invalid managed proxy configuration: {0}")]
    Configuration(&'static str),
    #[error("managed proxy connection limit reached")]
    Busy,
    #[error("managed proxy request timed out")]
    TimedOut,
    #[error("managed proxy could not resolve the approved target")]
    Resolution,
    #[error("managed proxy could not connect to the approved target")]
    Connection,
    #[error("managed proxy upstream authentication was rejected")]
    UpstreamAuthentication,
    #[error("managed proxy upstream refused the pinned target or returned an invalid response")]
    Upstream,
    #[error("managed proxy host TLS verification failed")]
    TlsVerification,
    #[error("managed proxy stream closed unexpectedly")]
    Stream,
}

impl ProxyError {
    pub fn denial(&self) -> Option<&ProxyDenial> {
        match self {
            Self::Denied(denial) => Some(denial),
            _ => None,
        }
    }
}

impl From<io::Error> for ProxyError {
    fn from(_: io::Error) -> Self {
        Self::Stream
    }
}

fn blocked_protocol() -> ProxyError {
    ProxyError::Denied(ProxyDenial {
        domain: None,
        port: None,
        reason: ProxyDenialReason::BlockedProtocol,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Target {
    domain: String,
    port: u16,
}

impl Target {
    fn denial(&self, reason: ProxyDenialReason) -> ProxyError {
        ProxyError::Denied(ProxyDenial {
            domain: Some(self.domain.clone()),
            port: Some(self.port),
            reason,
        })
    }
}

/// Proxy engine shared by all connections for one sandbox instance.
pub struct ManagedProxy {
    config: ManagedProxyConfig,
    policy: NetworkPolicy,
    dns_servers: Vec<SocketAddr>,
    connections: Semaphore,
}

impl ManagedProxy {
    pub fn new(config: ManagedProxyConfig, policy: NetworkPolicy) -> Result<Self, ProxyError> {
        let NetworkPolicy::ProxyOnly { endpoint, .. } = &policy else {
            return Err(ProxyError::Configuration(
                "a ProxyOnly network policy is required",
            ));
        };
        if !endpoint.ip().is_loopback() {
            return Err(ProxyError::Configuration(
                "a numeric loopback listener is required",
            ));
        }
        config.validate()?;
        let dns_servers = config
            .dns_servers()
            .map_or_else(dns::system_servers, <[SocketAddr]>::to_vec);

        Ok(Self {
            config,
            policy,
            dns_servers,
            connections: Semaphore::new(MAX_CONNECTIONS),
        })
    }

    /// Read a single HTTP request or SOCKS5 session. Dropping the future closes
    /// both sides of any established connection.
    pub async fn serve<S>(&self, client: S) -> Result<(), ProxyError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        self.serve_with_denials(client, |_| {}).await
    }

    /// The observer runs before replying with a denial or closing a denied
    /// tunnel. Record these events on the associated launch, not globally.
    pub async fn serve_with_denials<S, F>(&self, client: S, on_denial: F) -> Result<(), ProxyError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        F: Fn(&ProxyDenial) + Sync,
    {
        let _permit = self
            .connections
            .try_acquire()
            .map_err(|_| ProxyError::Busy)?;
        timeout(
            CONNECTION_TIMEOUT,
            self.serve_inner(BufReader::new(client), &on_denial),
        )
        .await
        .map_err(|_| ProxyError::TimedOut)?
    }

    async fn serve_inner<S>(
        &self,
        mut client: BufReader<S>,
        on_denial: &(impl Fn(&ProxyDenial) + Sync),
    ) -> Result<(), ProxyError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        match timeout(HANDSHAKE_TIMEOUT, client.fill_buf())
            .await
            .map_err(|_| ProxyError::TimedOut)??
            .first()
        {
            None => Ok(()),
            Some(5) => self.socks(&mut client, on_denial).await,
            Some(_) => self.http(&mut client, on_denial).await,
        }
    }

    fn authorize(&self, target: &Target, using_tls: bool) -> Result<(), ProxyError> {
        let reason = if self.config.is_domain_denied(&target.domain) {
            ProxyDenialReason::ExplicitlyDenied
        } else if target.port != if using_tls { 443 } else { 80 } {
            ProxyDenialReason::BlockedProtocol
        } else if !self.config.allowed(&target.domain) {
            ProxyDenialReason::NotAllowed
        } else if !using_tls && !self.config.http_allowed(&target.domain) {
            ProxyDenialReason::BlockedProtocol
        } else {
            return Ok(());
        };
        Err(target.denial(reason))
    }

    async fn resolve_target(&self, target: &Target) -> Result<Vec<SocketAddr>, ProxyError> {
        let resolved = timeout(
            CONNECT_TIMEOUT,
            dns::resolve(&self.dns_servers, &target.domain),
        )
        .await
        .map_err(|_| ProxyError::TimedOut)??;
        if resolved
            .aliases
            .iter()
            .any(|alias| self.config.is_domain_denied(alias))
        {
            return Err(target.denial(ProxyDenialReason::ExplicitlyDenied));
        }
        let addresses: Vec<_> = resolved
            .addresses
            .into_iter()
            .map(|ip| SocketAddr::new(ip, target.port))
            .collect();
        self.validate_addresses(target, &addresses)?;
        Ok(addresses)
    }

    fn validate_addresses(
        &self,
        target: &Target,
        addresses: &[SocketAddr],
    ) -> Result<(), ProxyError> {
        if addresses.is_empty()
            || addresses
                .iter()
                .any(|address| !self.policy.allows_destination(address.ip()))
        {
            return Err(target.denial(ProxyDenialReason::IneligibleDestination));
        }
        let host = host_interface_addresses()?;
        if addresses.iter().any(|address| {
            classify_destination(address.ip(), &host) != Some(DestinationGroup::Public)
        }) {
            return Err(target.denial(ProxyDenialReason::IneligibleDestination));
        }
        Ok(())
    }

    async fn connect(
        &self,
        target: &Target,
        using_tls: bool,
    ) -> Result<BoxProxyStream, ProxyError> {
        let addresses = self.resolve_target(target).await?;
        match self.config.upstream(using_tls) {
            Some(upstream) => self.connect_via_upstream(upstream, &addresses).await,
            None => Ok(Box::new(connect_numeric(&addresses).await?)),
        }
    }

    async fn connect_via_upstream(
        &self,
        upstream: &config::EnterpriseUpstream,
        addresses: &[SocketAddr],
    ) -> Result<BoxProxyStream, ProxyError> {
        let upstream_addresses = match upstream.host.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, upstream.port)],
            Err(_) => timeout(
                CONNECT_TIMEOUT,
                tokio::net::lookup_host((format!("{}.", upstream.host).as_str(), upstream.port)),
            )
            .await
            .map_err(|_| ProxyError::TimedOut)?
            .map_err(|_| ProxyError::Upstream)?
            .collect(),
        };
        // An enterprise server gets a validated numeric CONNECT target, so it
        // cannot re-resolve the sandbox's requested origin.
        timeout(CONNECT_TIMEOUT, async {
            for address in addresses {
                let mut stream: BoxProxyStream =
                    Box::new(connect_numeric(&upstream_addresses).await?);
                if upstream.tls {
                    stream = self.verify_tls(&upstream.host, stream).await?;
                }
                let mut request = format!("CONNECT {address} HTTP/1.1\r\nHost: {address}\r\n");
                if let Some(authorization) = &upstream.authorization {
                    request.push_str("Proxy-Authorization: ");
                    request.push_str(authorization);
                    request.push_str("\r\n");
                }
                request.push_str("\r\n");
                stream.write_all(request.as_bytes()).await?;
                let mut stream = BufReader::new(stream);
                let response = http::read_head(&mut stream).await?;
                match http::response_status(&response)? {
                    200..=299 => return Ok(Box::new(stream) as BoxProxyStream),
                    407 => return Err(ProxyError::UpstreamAuthentication),
                    _ => {}
                }
            }
            Err(ProxyError::Upstream)
        })
        .await
        .map_err(|_| ProxyError::TimedOut)?
    }

    async fn verify_tls(
        &self,
        name: &str,
        stream: BoxProxyStream,
    ) -> Result<BoxProxyStream, ProxyError> {
        let connector = self
            .config
            .tls_connector()
            .ok_or(ProxyError::Configuration(
                "a host TLS verifier is required for HTTPS forwarding",
            ))?;
        timeout(HANDSHAKE_TIMEOUT, connector.connect(name, stream))
            .await
            .map_err(|_| ProxyError::TimedOut)?
            .map_err(|_| ProxyError::TlsVerification)
    }

    async fn prepare_origin(
        &self,
        request: &http::Request,
        mut upstream: BoxProxyStream,
    ) -> Result<(BoxProxyStream, Vec<u8>), ProxyError> {
        let authorization = if request.using_tls() {
            upstream = self.verify_tls(&request.target.domain, upstream).await?;
            self.config.authorization(&request.target.domain)
        } else {
            None
        };
        Ok((upstream, request.origin_head(authorization)))
    }

    async fn http<S>(
        &self,
        client: &mut BufReader<S>,
        on_denial: &(impl Fn(&ProxyDenial) + Sync),
    ) -> Result<(), ProxyError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let request = timeout(HANDSHAKE_TIMEOUT, http::Request::read(client))
            .await
            .map_err(|_| ProxyError::TimedOut)?;
        let request = match request {
            Ok(request) => request,
            Err(error) => return reject_http(client, error, on_denial).await,
        };
        if let Err(error) = self.authorize(&request.target, request.using_tls()) {
            return reject_http(client, error, on_denial).await;
        }

        if request.connect {
            // The ClientHello is only sent after a successful CONNECT reply.
            // No upstream socket is opened before the matching SNI is verified.
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await?;
            return self.tunnel(client, &request.target, on_denial).await;
        }

        if request.using_tls() && self.config.tls_connector().is_none() {
            return reject_http(
                client,
                request.target.denial(ProxyDenialReason::BlockedProtocol),
                on_denial,
            )
            .await;
        }
        let upstream = match self.connect(&request.target, request.using_tls()).await {
            Ok(stream) => stream,
            Err(error) => return reject_http(client, error, on_denial).await,
        };
        let (mut upstream, head) = match self.prepare_origin(&request, upstream).await {
            Ok(prepared) => prepared,
            Err(error) => return reject_http(client, error, on_denial).await,
        };
        upstream.write_all(&head).await?;
        let mut body = (&mut *client).take(request.body_length);
        transfer(&mut body, &mut upstream, None).await?;
        if body.limit() != 0 {
            return Err(blocked_protocol());
        }
        upstream.flush().await?;
        transfer(&mut upstream, client, None).await
    }

    async fn socks<S>(
        &self,
        client: &mut S,
        on_denial: &(impl Fn(&ProxyDenial) + Sync),
    ) -> Result<(), ProxyError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let target = timeout(HANDSHAKE_TIMEOUT, socks::read_target(client))
            .await
            .map_err(|_| ProxyError::TimedOut)??;
        if let Err(error) = self.authorize(&target, true) {
            report_denial(&error, on_denial);
            socks::reply(client, 2).await?;
            return Err(error);
        }
        socks::reply(client, 0).await?;
        self.tunnel(client, &target, on_denial).await
    }

    async fn tunnel<S>(
        &self,
        client: &mut S,
        target: &Target,
        on_denial: &(impl Fn(&ProxyDenial) + Sync),
    ) -> Result<(), ProxyError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let outcome = async {
            let hello = timeout(
                HANDSHAKE_TIMEOUT,
                tls_hello::read_matching(client, &target.domain),
            )
            .await
            .map_err(|_| ProxyError::TimedOut)?
            .map_err(|_| target.denial(ProxyDenialReason::BlockedProtocol))?;
            let mut upstream = self.connect(target, true).await?;
            upstream.write_all(&hello).await?;
            relay(client, &mut upstream).await
        }
        .await;
        if let Err(error) = &outcome {
            report_denial(error, on_denial);
        }
        outcome
    }
}

fn report_denial(error: &ProxyError, on_denial: &(impl Fn(&ProxyDenial) + Sync)) {
    if let Some(denial) = error.denial() {
        on_denial(denial);
    }
}

async fn reject_http(
    client: &mut (impl AsyncWrite + Unpin),
    error: ProxyError,
    on_denial: &(impl Fn(&ProxyDenial) + Sync),
) -> Result<(), ProxyError> {
    report_denial(&error, on_denial);
    http::reject(client, error).await
}

async fn read_array<const N: usize>(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<[u8; N]> {
    let mut buffer = [0; N];
    stream.read_exact(&mut buffer).await?;
    Ok(buffer)
}

async fn connect_numeric(addresses: &[SocketAddr]) -> Result<TcpStream, ProxyError> {
    timeout(CONNECT_TIMEOUT, async {
        for address in addresses {
            if let Ok(stream) = TcpStream::connect(address).await {
                return Ok(stream);
            }
        }
        Err(ProxyError::Connection)
    })
    .await
    .map_err(|_| ProxyError::TimedOut)?
}

async fn transfer(
    reader: &mut (impl AsyncRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    activity: Option<(&AtomicU64, Instant)>,
) -> Result<(), ProxyError> {
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let count = if activity.is_some() {
            reader.read(&mut buffer).await?
        } else {
            timeout(IDLE_TIMEOUT, reader.read(&mut buffer))
                .await
                .map_err(|_| ProxyError::TimedOut)??
        };
        if count == 0 {
            return Ok(());
        }
        timeout(IDLE_TIMEOUT, writer.write_all(&buffer[..count]))
            .await
            .map_err(|_| ProxyError::TimedOut)??;
        if let Some((latest, start)) = activity {
            latest.store(start.elapsed().as_secs(), Ordering::Relaxed);
        }
    }
}

async fn relay(
    client: &mut (impl AsyncRead + AsyncWrite + Unpin),
    upstream: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> Result<(), ProxyError> {
    let start = Instant::now();
    let latest = AtomicU64::new(0);
    let (mut client_rx, mut client_tx) = tokio::io::split(client);
    let (mut remote_rx, mut remote_tx) = tokio::io::split(upstream);
    let exchange = async {
        tokio::try_join!(
            async {
                transfer(&mut client_rx, &mut remote_tx, Some((&latest, start))).await?;
                remote_tx.shutdown().await.map_err(ProxyError::from)
            },
            async {
                transfer(&mut remote_rx, &mut client_tx, Some((&latest, start))).await?;
                client_tx.shutdown().await.map_err(ProxyError::from)
            }
        )?;
        Ok(())
    };
    let idle = async {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if start
                .elapsed()
                .as_secs()
                .saturating_sub(latest.load(Ordering::Relaxed))
                >= IDLE_TIMEOUT.as_secs()
            {
                return Err(ProxyError::TimedOut);
            }
        }
    };
    tokio::select! { outcome = exchange => outcome, outcome = idle => outcome }
}

#[cfg(unix)]
fn host_interface_addresses() -> Result<Vec<IpAddr>, ProxyError> {
    use std::net::{Ipv4Addr, Ipv6Addr};

    let mut interfaces = std::ptr::null_mut();
    // SAFETY: getifaddrs initializes the pointer on success. Its linked list and
    // sockaddr storage stay alive until freeifaddrs after the traversal.
    if unsafe { libc::getifaddrs(&mut interfaces) } != 0 {
        return Err(ProxyError::Configuration(
            "could not inspect host interface addresses",
        ));
    }
    let mut addresses = Vec::new();
    let mut entry = interfaces;
    // SAFETY: the getifaddrs list remains live until freeifaddrs, and sa_family selects the layout.
    unsafe {
        while let Some(interface) = entry.as_ref() {
            if let Some(address) = interface.ifa_addr.as_ref() {
                match i32::from(address.sa_family) {
                    libc::AF_INET => {
                        let address = &*interface.ifa_addr.cast::<libc::sockaddr_in>();
                        addresses
                            .push(Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes()).into());
                    }
                    libc::AF_INET6 => {
                        let address = &*interface.ifa_addr.cast::<libc::sockaddr_in6>();
                        addresses.push(Ipv6Addr::from(address.sin6_addr.s6_addr).into());
                    }
                    _ => {}
                }
            }
            entry = interface.ifa_next;
        }
        libc::freeifaddrs(interfaces);
    }
    Ok(addresses)
}

#[cfg(not(unix))]
fn host_interface_addresses() -> Result<Vec<IpAddr>, ProxyError> {
    Err(ProxyError::Configuration(
        "host interface verification is unavailable",
    ))
}

#[cfg(test)]
mod tests;
