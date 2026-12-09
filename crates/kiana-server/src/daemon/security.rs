//! Loopback checks, origin policy, and request limits for the daemon.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;

use hyper::header::{self, HeaderValue};
use hyper::http::uri::Authority;
use hyper::{Request, Response, StatusCode, Uri};
use tokio::time::Instant;

use super::{ServerBody, full_body, text_response};

pub(super) const TICKET_TTL: Duration = Duration::from_secs(30);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_TICKETS: usize = 256;
const MAX_RATE_SOURCES: usize = 1024;

#[derive(Clone, Copy)]
pub(super) enum Endpoint {
    Tcp(SocketAddr),
    #[cfg(unix)]
    Unix,
}

impl Endpoint {
    pub(super) fn port(self) -> u16 {
        match self {
            Self::Tcp(address) => address.port(),
            #[cfg(unix)]
            Self::Unix => 0,
        }
    }

    pub(super) fn valid_host(self, request: &Request<impl Sized>) -> bool {
        if request.uri().authority().is_some() {
            return false;
        }
        one_header(request, "host")
            .and_then(|header| header.parse::<Authority>().ok())
            .is_some_and(|authority| self.matches_authority(&authority))
    }

    fn matches_authority(self, authority: &Authority) -> bool {
        if authority.as_str().contains('@') {
            return false;
        }
        let host = authority.host().trim_matches(['[', ']']);
        let localhost = host.eq_ignore_ascii_case("localhost");
        let ip = host.parse::<IpAddr>().ok();
        let port = if authority.as_str().len() == authority.host().len() {
            80
        } else if let Some(port) = authority.port_u16() {
            port
        } else {
            return false;
        };
        match self {
            Self::Tcp(address) => {
                port == address.port()
                    && (ip == Some(address.ip())
                        || localhost
                            && match address.ip() {
                                IpAddr::V4(ip) => ip == Ipv4Addr::LOCALHOST,
                                IpAddr::V6(ip) => ip == Ipv6Addr::LOCALHOST,
                            })
            }
            #[cfg(unix)]
            Self::Unix => port == 80 && (localhost || ip.is_some_and(|ip| ip.is_loopback())),
        }
    }

    pub(super) fn ticket_origin(self, request: &Request<impl Sized>) -> Option<&str> {
        let origin = one_header(request, "origin")?;
        // Browsers can send Origin on a same-origin POST and omit it on the following GET.
        (!self.same_origin(request, origin)).then_some(origin)
    }

    fn same_origin(self, request: &Request<impl Sized>, origin: &str) -> bool {
        origin.parse::<Uri>().is_ok_and(|origin| {
            origin.scheme_str() == Some("http")
                && origin.path() == "/"
                && origin.query().is_none()
                && origin.authority().is_some_and(|authority| {
                    self.matches_authority(authority)
                        && one_header(request, "host")
                            .is_some_and(|host| authority.as_str().eq_ignore_ascii_case(host))
                })
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RateSource {
    Tcp(IpAddr),
    #[cfg(unix)]
    Unix,
}

pub(super) fn require_loopback(address: SocketAddr) -> io::Result<()> {
    if address.ip().is_loopback() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "daemon requires a loopback bind address",
        ))
    }
}

pub(super) fn one_header<'a>(request: &'a Request<impl Sized>, name: &str) -> Option<&'a str> {
    let mut values = request.headers().get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

pub(super) fn allow_origin(
    request: &Request<impl Sized>,
    endpoint: Endpoint,
    allowed: &[String],
) -> Result<Option<HeaderValue>, ()> {
    if !request.headers().contains_key(header::ORIGIN) {
        return Ok(None);
    }
    let origin = one_header(request, "origin").ok_or(())?;
    if matches!(origin, "*" | "null")
        || !endpoint.same_origin(request, origin)
            && !allowed.iter().any(|candidate| candidate == origin)
    {
        return Err(());
    }
    Ok(request.headers().get(header::ORIGIN).cloned())
}

pub(super) fn with_cors(
    mut response: Response<ServerBody>,
    origin: Option<HeaderValue>,
) -> Response<ServerBody> {
    let headers = response.headers_mut();
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    if let Some(origin) = origin {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static("etag"),
        );
    }
    response
}

pub(super) fn preflight(
    request: &Request<impl Sized>,
    origin: Option<&HeaderValue>,
    is_control: bool,
) -> Response<ServerBody> {
    let allowed_method = match request.uri().path() {
        "/events" | "/events/latest" | "/healthz" => "GET",
        "/events/ticket" => "POST",
        "/pair" | "/rpc" if is_control => "POST",
        _ => return text_response(StatusCode::NOT_FOUND, "not found"),
    };
    preflight_response(request, origin, &[allowed_method])
}

pub(super) fn preflight_ide(
    request: &Request<impl Sized>,
    origin: Option<&HeaderValue>,
) -> Response<ServerBody> {
    preflight_response(request, origin, &["GET", "POST", "PUT"])
}

pub(super) fn preflight_response(
    request: &Request<impl Sized>,
    origin: Option<&HeaderValue>,
    allowed_methods: &[&str],
) -> Response<ServerBody> {
    let allowed_method = one_header(request, "access-control-request-method");
    if origin.is_none()
        || !allowed_method.is_some_and(|method| allowed_methods.contains(&method))
        || request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_HEADERS)
            && !one_header(request, "access-control-request-headers")
                .is_some_and(|headers| headers.split(',').all(allowed_header))
    {
        return text_response(StatusCode::FORBIDDEN, "invalid preflight");
    }
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            allowed_method.expect("validated method"),
        )
        .header(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            "authorization, content-type, if-none-match, last-event-id, x-kiana-client",
        )
        .header(header::ACCESS_CONTROL_MAX_AGE, "300")
        .header(
            header::VARY,
            "Access-Control-Request-Method, Access-Control-Request-Headers",
        )
        .body(full_body(""))
        .expect("preflight response")
}

pub(super) fn is_loopback_origin(origin: &str) -> bool {
    if matches!(
        origin,
        "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost"
    ) {
        return true;
    }
    origin.parse::<Uri>().is_ok_and(|uri| {
        matches!(uri.scheme_str(), Some("http" | "https"))
            && uri.path() == "/"
            && uri.query().is_none()
            && uri.authority().is_some_and(|authority| {
                let host = authority.host().trim_matches(['[', ']']);
                !authority.as_str().contains('@')
                    && (authority.as_str().len() == authority.host().len()
                        || authority.port_u16().is_some())
                    && (host.eq_ignore_ascii_case("localhost")
                        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
            })
    })
}

fn allowed_header(header: &str) -> bool {
    [
        "authorization",
        "content-type",
        "if-none-match",
        "last-event-id",
        "x-kiana-client",
    ]
    .iter()
    .any(|allowed| header.trim().eq_ignore_ascii_case(allowed))
}

pub(super) struct RateWindow {
    start: Instant,
    used: u32,
}

impl Default for RateWindow {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            used: 0,
        }
    }
}

impl RateWindow {
    fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= RATE_WINDOW
    }

    pub(super) fn take(&mut self, limit: u32, now: Instant) -> bool {
        if self.expired(now) {
            self.start = now;
            self.used = 0;
        }
        if self.used >= limit {
            return false;
        }
        self.used += 1;
        true
    }
}

struct Ticket {
    source: RateSource,
    origin: Option<String>,
    expires_at: Instant,
}

#[derive(Default)]
pub(super) struct Admission {
    sources: Mutex<HashMap<RateSource, RateWindow>>,
    tickets: Mutex<HashMap<String, Ticket>>,
}

impl Admission {
    pub(super) fn allow_source(&self, source: RateSource, limit: u32) -> bool {
        let now = Instant::now();
        let mut sources = crate::lock_unpoisoned(&self.sources);
        if sources.len() >= MAX_RATE_SOURCES && !sources.contains_key(&source) {
            sources.retain(|_, window| !window.expired(now));
            if sources.len() >= MAX_RATE_SOURCES {
                return false;
            }
        }
        sources.entry(source).or_default().take(limit, now)
    }

    pub(super) fn issue_ticket(
        &self,
        source: RateSource,
        origin: Option<String>,
    ) -> Option<String> {
        let now = Instant::now();
        let mut tickets = crate::lock_unpoisoned(&self.tickets);
        tickets.retain(|_, ticket| now < ticket.expires_at);
        if tickets.len() >= MAX_TICKETS {
            return None;
        }
        let secret = uuid::Uuid::new_v4().simple().to_string();
        tickets.insert(
            secret.clone(),
            Ticket {
                source,
                origin,
                expires_at: now + TICKET_TTL,
            },
        );
        Some(secret)
    }

    pub(super) fn consume_ticket(
        &self,
        secret: &str,
        source: RateSource,
        origin: Option<&str>,
    ) -> bool {
        let mut tickets = crate::lock_unpoisoned(&self.tickets);
        let matches = tickets.get(secret).is_some_and(|ticket| {
            ticket.source == source
                && ticket.origin.as_deref() == origin
                && Instant::now() < ticket.expires_at
        });
        if matches {
            tickets.remove(secret);
        }
        matches
    }

    pub(super) fn purge_expired(&self) {
        let now = Instant::now();
        crate::lock_unpoisoned(&self.sources).retain(|_, window| !window.expired(now));
        crate::lock_unpoisoned(&self.tickets).retain(|_, ticket| now < ticket.expires_at);
    }
}

#[test]
fn tickets_expire_at_the_thirty_second_boundary() {
    let admission = Admission::default();
    let source = RateSource::Tcp(Ipv4Addr::LOCALHOST.into());
    let issued_at = Instant::now();
    let ticket = admission.issue_ticket(source, None).unwrap();
    {
        let mut tickets = admission.tickets.lock().unwrap();
        let record = tickets.get_mut(&ticket).unwrap();
        assert!(record.expires_at >= issued_at + TICKET_TTL);
        record.expires_at = Instant::now();
    }
    assert!(!admission.consume_ticket(&ticket, source, None));
    admission.purge_expired();
    assert!(admission.tickets.lock().unwrap().is_empty());
}
