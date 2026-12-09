use std::collections::BTreeSet;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use super::config::split_authority;
use super::{ProxyError, Target, blocked_protocol, canonical_domain};

const MAX_HEAD: usize = 32 * 1024;
const MAX_BODY: u64 = 16 * 1024 * 1024;
const MAX_HEADERS: usize = 128;

pub(super) struct Request {
    pub(super) target: Target,
    pub(super) connect: bool,
    pub(super) body_length: u64,
    tls: bool,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Request {
    pub(super) async fn read(client: &mut (impl AsyncBufRead + Unpin)) -> Result<Self, ProxyError> {
        Self::parse(&read_head(client).await?)
    }

    fn parse(head: &[u8]) -> Result<Self, ProxyError> {
        let head = header_text(head)?;
        let mut lines = head.split("\r\n");
        let line = lines.next().ok_or_else(blocked_protocol)?;
        let [method, target, version] = line
            .split(' ')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| blocked_protocol())?;
        let connect = method == "CONNECT";
        if (!connect
            && !matches!(
                method,
                "GET" | "HEAD" | "OPTIONS" | "POST" | "PUT" | "PATCH" | "DELETE"
            ))
            || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
        {
            return Err(blocked_protocol());
        }

        let (tls, target, path) = if connect {
            (true, parse_authority(target, None)?, String::new())
        } else {
            absolute_uri(target)?
        };
        let default_port = if tls { 443 } else { 80 };
        let mut host = None;
        let mut body_length = None;
        let mut hop_headers = BTreeSet::new();
        let mut headers = Vec::new();
        for (index, line) in lines.enumerate() {
            if index >= MAX_HEADERS {
                return Err(blocked_protocol());
            }
            let Some((key, value)) = line.split_once(':') else {
                return Err(blocked_protocol());
            };
            if !field_name(key)
                || !value
                    .bytes()
                    .all(|byte| matches!(byte, b'\t' | 0x20..=0x7e))
            {
                return Err(blocked_protocol());
            }
            let key = key.to_ascii_lowercase();
            let value = value.trim_matches([' ', '\t']);
            match key.as_str() {
                "host" => {
                    if host
                        .replace(parse_authority(value, Some(default_port))?)
                        .is_some()
                    {
                        return Err(blocked_protocol());
                    }
                }
                "content-length" => {
                    if value.is_empty()
                        || !value.bytes().all(|byte| byte.is_ascii_digit())
                        || body_length
                            .replace(value.parse::<u64>().map_err(|_| blocked_protocol())?)
                            .is_some()
                    {
                        return Err(blocked_protocol());
                    }
                }
                "transfer-encoding" | "upgrade" | "expect" => return Err(blocked_protocol()),
                "connection" | "proxy-connection" => {
                    for token in value.split(',').map(str::trim) {
                        if !field_name(token) {
                            return Err(blocked_protocol());
                        }
                        hop_headers.insert(token.to_ascii_lowercase());
                    }
                }
                "keep-alive" | "proxy-authorization" | "proxy-authenticate" | "te" | "trailer" => {}
                _ => headers.push((key, value.to_owned())),
            }
        }
        let body_length = body_length.unwrap_or(0);
        if host.as_ref() != Some(&target)
            || body_length > MAX_BODY
            || (connect && body_length != 0)
            || hop_headers.contains("host")
            || hop_headers.contains("content-length")
        {
            return Err(target.denial(super::ProxyDenialReason::BlockedProtocol));
        }
        headers.retain(|(key, _)| !hop_headers.contains(key));

        Ok(Self {
            target,
            connect,
            tls,
            body_length,
            method: method.to_owned(),
            path,
            headers,
        })
    }

    pub(super) fn using_tls(&self) -> bool {
        self.tls
    }

    /// Serialize one server-facing origin-form request. The caller may supply
    /// a host credential only after authenticating the target over TLS.
    pub(super) fn origin_head(&self, authorization: Option<&str>) -> Vec<u8> {
        use std::fmt::Write;

        let authorization = authorization.filter(|_| self.tls);
        let mut output = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            self.method, self.path, self.target.domain
        );
        if self.body_length != 0 || matches!(self.method.as_str(), "POST" | "PUT" | "PATCH") {
            let _ = write!(output, "Content-Length: {}\r\n", self.body_length);
        }
        for (key, value) in &self.headers {
            if key != "authorization" || authorization.is_none() {
                let _ = write!(output, "{key}: {value}\r\n");
            }
        }
        if let Some(value) = authorization {
            let _ = write!(output, "Authorization: {value}\r\n");
        }
        output.push_str("\r\n");
        output.into_bytes()
    }
}

fn field_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&byte))
}

fn absolute_uri(value: &str) -> Result<(bool, Target, String), ProxyError> {
    let (scheme, remainder) = value.split_once("://").ok_or_else(blocked_protocol)?;
    let tls = if scheme.eq_ignore_ascii_case("http") {
        false
    } else if scheme.eq_ignore_ascii_case("https") {
        true
    } else {
        return Err(blocked_protocol());
    };
    let offset = remainder.find(['/', '?']).unwrap_or(remainder.len());
    let (authority, path) = remainder.split_at(offset);
    if !path
        .bytes()
        .all(|byte| matches!(byte, 0x21..=0x7e) && !matches!(byte, b'#' | b'\\'))
        || path.starts_with("//")
    {
        return Err(blocked_protocol());
    }
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    Ok((
        tls,
        parse_authority(authority, Some(if tls { 443 } else { 80 }))?,
        path,
    ))
}

fn parse_authority(value: &str, default_port: Option<u16>) -> Result<Target, ProxyError> {
    let (domain, port) = split_authority(value).ok_or_else(blocked_protocol)?;
    let domain = canonical_domain(domain).map_err(|_| blocked_protocol())?;
    let port = port.or(default_port).ok_or_else(blocked_protocol)?;
    Ok(Target { domain, port })
}

pub(super) async fn read_head(
    stream: &mut (impl AsyncBufRead + Unpin),
) -> Result<Vec<u8>, ProxyError> {
    let mut header = Vec::new();
    loop {
        let buffer = stream.fill_buf().await?;
        if buffer.is_empty() {
            return Err(blocked_protocol());
        }
        let remaining = MAX_HEAD - header.len();
        let mut consumed = 0;
        let mut complete = false;
        for &byte in buffer.iter().take(remaining) {
            header.push(byte);
            consumed += 1;
            if header.ends_with(b"\r\n\r\n") {
                complete = true;
                break;
            }
        }
        stream.consume(consumed);
        if complete {
            return Ok(header);
        }
        if header.len() == MAX_HEAD {
            return Err(blocked_protocol());
        }
    }
}

fn header_text(head: &[u8]) -> Result<&str, ProxyError> {
    let head = head
        .strip_suffix(b"\r\n\r\n")
        .ok_or_else(blocked_protocol)?;
    std::str::from_utf8(head).map_err(|_| blocked_protocol())
}

pub(super) fn response_status(head: &[u8]) -> Result<u16, ProxyError> {
    let line = header_text(head)
        .map_err(|_| ProxyError::Upstream)?
        .split("\r\n")
        .next()
        .ok_or(ProxyError::Upstream)?;
    let mut fields = line.splitn(3, ' ');
    if !matches!(fields.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return Err(ProxyError::Upstream);
    }
    let status = fields.next().ok_or(ProxyError::Upstream)?;
    if status.len() != 3 || !status.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ProxyError::Upstream);
    }
    status.parse().map_err(|_| ProxyError::Upstream)
}

pub(super) async fn reject(
    client: &mut (impl AsyncWrite + Unpin),
    error: ProxyError,
) -> Result<(), ProxyError> {
    let status = match error {
        ProxyError::Denied(_) => "403 Forbidden",
        ProxyError::TimedOut => "504 Gateway Timeout",
        ProxyError::Busy => "503 Service Unavailable",
        _ => "502 Bad Gateway",
    };
    // Do not reflect request headers, DNS details, or upstream bodies.
    let response = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let _ = client.write_all(response.as_bytes()).await;
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_host_and_origin_form_are_emitted_without_hop_headers() {
        let request = Request::parse(b"GET http://INDEX.crates.io.:80/index HTTP/1.1\r\nHost: Index.Crates.io\r\nConnection: Foo\r\nFoo: remove\r\nProxy-Authorization: secret\r\nX-Custom: ok\r\n\r\n").unwrap();
        assert_eq!(
            request.origin_head(None),
            b"GET /index HTTP/1.1\r\nHost: index.crates.io\r\nConnection: close\r\nx-custom: ok\r\n\r\n",
        );
    }

    #[test]
    fn malformed_absolute_targets_and_header_smuggling_are_rejected() {
        for (target, headers) in [
            ("http://crates.io/x", "Host: pypi.org"),
            ("http://crates.io/x", "Host: crates.io\r\nHost: crates.io"),
            ("http://crates.io/x", "Host : crates.io"),
            (
                "http://crates.io/x",
                "Host: crates.io\r\n Transfer-Encoding: chunked",
            ),
            (
                "http://crates.io/x",
                "Host: crates.io\r\nTransfer-Encoding: chunked",
            ),
            (
                "http://crates.io/x",
                "Host: crates.io\r\nContent-Length: 0\r\nContent-Length: 4",
            ),
            (
                "http://crates.io/x",
                "Host: crates.io\r\nConnection: Content-Length",
            ),
            ("http://crates.io@pypi.org/x", "Host: pypi.org"),
            ("http://crates.io\\x", "Host: crates.io"),
            ("http://crates.io/x#hidden", "Host: crates.io"),
            ("http://crates.io//pypi.org/x", "Host: crates.io"),
            ("http://169.254.169.254/x", "Host: 169.254.169.254"),
        ] {
            let head = format!("GET {target} HTTP/1.1\r\n{headers}\r\n\r\n");
            assert!(
                Request::parse(head.as_bytes()).is_err(),
                "{target} {headers}"
            );
        }
    }

    #[test]
    fn credential_is_emitted_only_in_explicit_https_origin_form() {
        let plain =
            Request::parse(b"GET http://api.github.com/x HTTP/1.1\r\nHost: api.github.com\r\n\r\n")
                .unwrap();
        let tls = Request::parse(b"GET https://api.github.com/x HTTP/1.1\r\nHost: api.github.com\r\nAuthorization: client\r\n\r\n").unwrap();
        assert!(
            !String::from_utf8(plain.origin_head(Some("Bearer broker")))
                .unwrap()
                .contains("broker")
        );
        let tls = String::from_utf8(tls.origin_head(Some("Bearer broker"))).unwrap();
        assert!(tls.contains("Authorization: Bearer broker\r\n"));
        assert!(!tls.contains("client"));
    }
}
