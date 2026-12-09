use crate::domain::normalize_domain_host;
use crate::request::{ActionKind, PermissionRequest};

pub(super) fn is_web_fetch_tool(tool: &str) -> bool {
    tool.eq_ignore_ascii_case("web_fetch") || tool.eq_ignore_ascii_case("webfetch")
}

fn valid_domain_labels(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

pub(super) fn validate_domain_pattern(pattern: &str) -> Result<String, &'static str> {
    let wildcard = pattern.strip_prefix("*.");
    let host = wildcard.unwrap_or(pattern);
    if host.contains('*') {
        return Err("域名通配符只能使用 *.example.com 形式");
    }
    if host.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("域名规则不能包含空白或控制字符");
    }
    if host.contains(['/', '?', '#', '\\', '%', '@']) {
        return Err("域名规则只能包含主机名或 IP 地址");
    }
    // 精确规则保留 WP04 的数字端口和 IPv6 写法。
    let label_source = host
        .rsplit_once(':')
        .filter(|(name, port)| {
            !name.contains(':')
                && !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map_or(host, |(name, _)| name);
    if label_source.ends_with(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}']) {
        return Err("域名规则不能以空标签结尾");
    }
    let normalized = normalize_domain_host(host).map_err(|error| error.message())?;
    if host.starts_with('[') && !normalized.contains(':') {
        return Err("域名规则的方括号只用于 IPv6 地址");
    }
    if normalized.parse::<std::net::IpAddr>().is_ok() {
        if wildcard.is_some() {
            return Err("域名通配符只能匹配 DNS 子域名");
        }
    } else if !valid_domain_labels(&normalized) {
        return Err("域名规则包含无效的 DNS 标签");
    }
    if wildcard.is_some() {
        if host.contains(':') {
            return Err("域名通配符不能包含端口");
        }
        Ok(format!("*.{normalized}"))
    } else {
        Ok(normalized)
    }
}

pub(super) fn domain_matches(pattern: &str, host: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix('*') {
        let Some((prefix, tail)) = host
            .len()
            .checked_sub(suffix.len())
            .and_then(|start| host.split_at_checked(start))
        else {
            return false;
        };
        tail.eq_ignore_ascii_case(suffix) && valid_domain_labels(prefix)
    } else {
        pattern.eq_ignore_ascii_case(host)
    }
}

pub(super) fn domain_content_host(request: &PermissionRequest) -> Option<String> {
    if request.action != ActionKind::Network
        || request.tool_name != "web_fetch"
        || !request.hosts.is_empty()
        || request.args.get("url").is_some()
        || request.args.get("urls").is_some()
    {
        return None;
    }
    let content = request
        .args
        .as_str()
        .or_else(|| request.args.get("content")?.as_str())?;
    let host = content.strip_prefix("domain:")?;
    if host.contains('*') {
        return None;
    }
    validate_domain_pattern(host).ok()
}
