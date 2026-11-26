//! 将规则与请求中的主机转换为可直接比较的形式。

use std::net::Ipv6Addr;

use url::Host;

/// 域名规则中的主机无效。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainError {
    Empty,
    SchemeOrPath,
    UnclosedBracket,
    InvalidSuffix,
    Wildcard,
    Whitespace,
    InvalidIpv6,
    InvalidHost,
}

impl DomainError {
    /// 用于 `invalid-domain` 诊断的说明。
    pub fn message(self) -> &'static str {
        match self {
            Self::Empty => "域名规则需要非空主机名",
            Self::SchemeOrPath => "域名规则只接受主机名或 IP 地址，不能包含协议或路径",
            Self::UnclosedBracket => "IPv6 地址缺少右方括号",
            Self::InvalidSuffix => "方括号后只能为空或包含冒号和数字端口",
            Self::Wildcard => "域名规则不能包含通配符",
            Self::Whitespace => "域名规则的主机名不能包含空白",
            Self::InvalidIpv6 => "域名规则中的 IPv6 地址无效",
            Self::InvalidHost => "域名规则中的主机名无效",
        }
    }
}

/// 规范化主机名或 IP 地址，去掉端口并将 IPv6 表示为不带括号的压缩形式。
pub fn normalize_domain_host(raw: &str) -> Result<String, DomainError> {
    // 校验与端口处理照抄 codex rule.rs:170-222。
    let mut host = raw.trim();
    if host.is_empty() {
        return Err(DomainError::Empty);
    }
    if host.contains("://") || host.contains('/') || host.contains('?') || host.contains('#') {
        return Err(DomainError::SchemeOrPath);
    }

    if let Some(stripped) = host.strip_prefix('[') {
        let Some((inside, rest)) = stripped.split_once(']') else {
            return Err(DomainError::UnclosedBracket);
        };
        let port_ok = rest
            .strip_prefix(':')
            .is_some_and(|port| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
        if !rest.is_empty() && !port_ok {
            return Err(DomainError::InvalidSuffix);
        }
        host = inside;
    } else if host.matches(':').count() == 1
        && let Some((candidate, port)) = host.rsplit_once(':')
        && !candidate.is_empty()
        && !port.is_empty()
        && port.chars().all(|c| c.is_ascii_digit())
    {
        host = candidate;
    }

    let host = host.trim_end_matches('.').trim().to_ascii_lowercase();
    if host.is_empty() {
        return Err(DomainError::Empty);
    }
    if host.contains('*') {
        return Err(DomainError::Wildcard);
    }
    if host.chars().any(char::is_whitespace) {
        return Err(DomainError::Whitespace);
    }

    // Kiana 额外规范化 IP 和 IDNA 域名。codex 不做 IDNA 转换。
    if host.contains(':') {
        return host
            .parse::<Ipv6Addr>()
            .map(|addr| addr.to_string())
            .map_err(|_| DomainError::InvalidIpv6);
    }
    match Host::parse(&host) {
        // IDNA 会把全角句点等映射为 `.`，因此转换后再去一次尾点。
        Ok(Host::Domain(domain)) => match domain.trim_end_matches('.') {
            "" => Err(DomainError::Empty),
            domain => Ok(domain.to_ascii_lowercase()),
        },
        Ok(Host::Ipv4(addr)) => Ok(addr.to_string()),
        Ok(Host::Ipv6(_)) | Err(_) => Err(DomainError::InvalidHost),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_domain_hosts_and_ip_literals() {
        for (raw, expected) in [
            ("  Example.COM.:443  ", "example.com"),
            ("例え.jp", "xn--r8jz45g.jp"),
            ("example.com\u{3002}", "example.com"),
            ("127.1", "127.0.0.1"),
            ("[0:0:0:0:0:0:0:1]:80", "::1"),
            ("::1", "::1"),
        ] {
            assert_eq!(normalize_domain_host(raw).as_deref(), Ok(expected), "{raw}");
        }
    }

    #[test]
    fn rejects_invalid_domain_hosts() {
        for (raw, expected) in [
            (" ", DomainError::Empty),
            ("...", DomainError::Empty),
            ("https://example.com", DomainError::SchemeOrPath),
            ("example.com/path", DomainError::SchemeOrPath),
            ("example.com?q=1", DomainError::SchemeOrPath),
            ("example.com#anchor", DomainError::SchemeOrPath),
            ("[::1", DomainError::UnclosedBracket),
            ("[::1]:", DomainError::InvalidSuffix),
            ("[::1]:http", DomainError::InvalidSuffix),
            ("[::1]80", DomainError::InvalidSuffix),
            ("*.example.com", DomainError::Wildcard),
            ("a b", DomainError::Whitespace),
            ("example.com:http", DomainError::InvalidIpv6),
            ("a@b", DomainError::InvalidHost),
        ] {
            assert_eq!(normalize_domain_host(raw), Err(expected), "{raw}");
        }
    }
}
