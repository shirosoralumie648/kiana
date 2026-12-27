//! Redact credentials and home directories from diagnostic text.

use std::cmp::Reverse;
mod controls;
mod sensitive;
use controls::clean_controls;
pub use controls::strip_controls;
pub use sensitive::{ScanContext, SensitiveFinding, SensitiveKind, scan_sensitive};

const REDACTED: &str = "[redacted]";
const KEYS: &str = "password passwd secret apikey xapikey xgoogapikey refreshtoken accesstoken \
clientsecret idtoken sessiontoken privatekey token authorization proxyauthorization cookie";

/// Recognize credential fields in structured data before serializing values.
pub fn is_sensitive_key(name: &str) -> bool {
    let mut buf = [0u8; 24];
    let mut len = 0;
    for byte in name.bytes().filter(|b| !matches!(b, b'_' | b'-')) {
        if len == buf.len() {
            return false;
        }
        buf[len] = byte.to_ascii_lowercase();
        len += 1;
    }
    KEYS.split_ascii_whitespace()
        .any(|key| key.as_bytes() == &buf[..len])
}

/// Counts replaced spans. A span matched by multiple rules counts once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct RedactionSummary {
    pub api_keys: usize,
    pub bearer_tokens: usize,
    pub secret_handles: usize,
    pub proxy_credentials: usize,
    pub environment_secrets: usize,
    pub home_paths: usize,
    pub other_credentials: usize,
}

impl RedactionSummary {
    pub fn merge(&mut self, other: Self) {
        self.api_keys += other.api_keys;
        self.bearer_tokens += other.bearer_tokens;
        self.secret_handles += other.secret_handles;
        self.proxy_credentials += other.proxy_credentials;
        self.environment_secrets += other.environment_secrets;
        self.home_paths += other.home_paths;
        self.other_credentials += other.other_credentials;
    }

    pub fn total(&self) -> usize {
        self.counts().into_iter().sum()
    }

    pub fn categories(&self) -> usize {
        self.counts()
            .into_iter()
            .filter(|&count| count != 0)
            .count()
    }

    fn counts(&self) -> [usize; 7] {
        [
            self.api_keys,
            self.bearer_tokens,
            self.secret_handles,
            self.proxy_credentials,
            self.environment_secrets,
            self.home_paths,
            self.other_credentials,
        ]
    }

    fn record(&mut self, kind: Kind, count: usize) {
        match kind {
            Kind::ApiKey => self.api_keys += count,
            Kind::Bearer => self.bearer_tokens += count,
            Kind::Handle => self.secret_handles += count,
            Kind::Proxy => self.proxy_credentials += count,
            Kind::Environment => self.environment_secrets += count,
            Kind::Home => self.home_paths += count,
            Kind::Other => self.other_credentials += count,
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    ApiKey,
    Bearer,
    Handle,
    Proxy,
    Environment,
    Home,
    Other,
}

struct Replacement {
    kind: Kind,
    start: usize,
    end: usize,
}

impl Replacement {
    fn whole(kind: Kind, end: usize) -> Self {
        Self {
            kind,
            start: 0,
            end,
        }
    }

    fn marker(&self) -> &'static str {
        if matches!(self.kind, Kind::Home) {
            "~"
        } else {
            REDACTED
        }
    }
}

/// 清理诊断文本，并保护调用者提供的机密值。
pub fn redact(text: &str, secrets: &[&str]) -> String {
    redact_text(text, secrets, &[], false).0
}

/// Whether a value is long enough to redact as a literal substring in diagnostics.
pub fn is_literal_secret(text: &str) -> bool {
    text.chars().take(8).count() == 8
}

/// Whether a value starts with a recognizable credential format.
pub fn has_credential_format(text: &str) -> bool {
    let text = text.trim();
    private_key_len(text).is_some()
        || api_key_len(text).is_some()
        || bearer_len(text).is_some()
        || strip_ascii_prefix(text, "ksh:").is_some_and(|tail| !tail.is_empty())
}

/// Redact diagnostic text while retaining line breaks, and count the replacements.
pub fn redact_with_summary(text: &str, secrets: &[&str]) -> (String, RedactionSummary) {
    redact_with_homes(text, secrets, &[])
}

/// Redact diagnostic text with explicit home directory prefixes in addition to standard paths.
pub fn redact_with_homes(
    text: &str,
    secrets: &[&str],
    homes: &[&str],
) -> (String, RedactionSummary) {
    redact_text(text, secrets, homes, true)
}

fn redact_text(
    text: &str,
    secrets: &[&str],
    homes: &[&str],
    multiline: bool,
) -> (String, RedactionSummary) {
    let known = known_secrets(secrets);
    let home_patterns = custom_home_patterns(homes);
    let mut summary = RedactionSummary::default();
    let mut raw = text.to_owned();
    for (secret, kind) in known
        .iter()
        .filter(|(secret, _)| secret.chars().any(char::is_control))
    {
        let count = raw.matches(secret).count();
        if count != 0 {
            raw = raw.replace(secret, REDACTED);
            summary.record(*kind, count);
        }
    }
    let clean = if multiline {
        clean_controls(&raw, true)
    } else {
        strip_controls(&raw)
    };
    let mut output = String::with_capacity(clean.len());
    let mut rest = clean.as_str();
    let mut previous = None;
    while let Some(ch) = rest.chars().next() {
        if let Some(tail) = rest.strip_prefix(REDACTED) {
            output.push_str(REDACTED);
            rest = tail;
            previous = Some(']');
        } else if let Some(replacement) =
            next_replacement(rest, previous, &known, &home_patterns, multiline)
        {
            output.push_str(&rest[..replacement.start]);
            output.push_str(replacement.marker());
            summary.record(replacement.kind, 1);
            rest = &rest[replacement.end..];
            previous = None;
        } else {
            output.push(ch);
            rest = &rest[ch.len_utf8()..];
            previous = Some(ch);
        }
    }
    (output, summary)
}

fn json_escaped(value: &str) -> String {
    let quoted = kiana_json::js_quote(value);
    quoted[1..quoted.len() - 1].to_owned()
}

fn custom_home_patterns(homes: &[&str]) -> Vec<(String, bool)> {
    let env_homes = ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(|name| std::env::var_os(name)?.into_string().ok());
    let mut patterns = Vec::new();
    for home in homes.iter().map(|s| (*s).to_owned()).chain(env_homes) {
        let trimmed = home.trim_end_matches(['/', '\\']);
        let b = trimmed.as_bytes();
        let win = b.len() > 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\');
        if !win && !(trimmed.starts_with('/') && trimmed.len() > 1) {
            continue;
        }
        let mut forms = vec![trimmed.to_owned()];
        if win {
            forms.extend([trimmed.replace('\\', "/"), trimmed.replace('/', "\\")]);
        }
        for form in forms {
            patterns.push((json_escaped(&form), win));
            if form.contains('/') {
                patterns.push((form.replace('/', r"\/"), win));
            }
            patterns.push((form, win));
        }
    }
    patterns.retain(|(text, _)| !text.is_empty());
    patterns.sort_by(|a, b| {
        Reverse(a.0.len())
            .cmp(&Reverse(b.0.len()))
            .then_with(|| a.cmp(b))
    });
    patterns.dedup();
    patterns
}

fn known_secrets(secrets: &[&str]) -> Vec<(String, Kind)> {
    let mut known: Vec<_> = std::env::vars_os()
        .filter(|(name, _)| name.to_str().is_some_and(is_kiana_environment_name))
        .filter_map(|(_, value)| {
            let value = value.into_string().ok()?;
            is_literal_secret(&value).then_some((value, Kind::Environment))
        })
        .chain(
            secrets
                .iter()
                .map(|secret| ((*secret).to_owned(), Kind::Other)),
        )
        .filter(|(value, _)| !value.is_empty())
        .collect();
    let escaped: Vec<_> = known
        .iter()
        .filter_map(|(value, kind)| {
            let contents = json_escaped(value);
            (contents != *value).then_some((contents, *kind))
        })
        .collect();
    known.extend(escaped);
    // Protect longer overlapping values before considering their prefixes.
    known.sort_by_key(|(value, _)| Reverse(value.len()));
    known
}

fn next_replacement(
    text: &str,
    previous: Option<char>,
    known: &[(String, Kind)],
    homes: &[(String, bool)],
    multiline: bool,
) -> Option<Replacement> {
    let at_boundary = !previous.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    let pattern = strip_ascii_prefix(text, "ksh:")
        .map(|_| Replacement::whole(Kind::Handle, value_len(text)))
        .or_else(|| proxy_replacement(text))
        .or_else(|| custom_home_replacement(text, previous, at_boundary, homes))
        .or_else(|| home_replacement(text, previous, at_boundary))
        .or_else(|| {
            at_boundary
                .then(|| credential_replacement(text, multiline))
                .flatten()
        });
    if let Some((secret, kind)) = known.iter().find(|(secret, _)| text.starts_with(secret))
        && pattern.as_ref().is_none_or(|item| secret.len() > item.end)
    {
        return Some(Replacement::whole(*kind, secret.len()));
    }
    pattern
}

fn credential_replacement(text: &str, multiline: bool) -> Option<Replacement> {
    private_key_len(text)
        .map(|len| Replacement::whole(Kind::Other, len))
        .or_else(|| api_key_len(text).map(|len| Replacement::whole(Kind::ApiKey, len)))
        .or_else(|| bearer_len(text).map(|len| Replacement::whole(Kind::Bearer, len)))
        .or_else(|| pairing_code_replacement(text))
        .or_else(|| keyed_replacement(text, multiline))
}

fn pairing_code_replacement(text: &str) -> Option<Replacement> {
    let rest = strip_ascii_prefix(text, "pairing code")?;
    let line = rest.split(['\r', '\n']).next()?;
    let label = trim_inline_space(line);
    let tail = match label.strip_prefix('(') {
        Some(qualifier) => trim_inline_space(qualifier.split_once(')')?.1),
        None => label,
    };
    let code = trim_inline_space(tail.strip_prefix(':')?);
    if code.starts_with(REDACTED) {
        return None;
    }
    let len = code
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        .count();
    let start = text.len() - rest.len() + line.len() - code.len();
    (len > 0).then_some(Replacement {
        kind: Kind::Other,
        start,
        end: start + len,
    })
}

fn private_key_len(text: &str) -> Option<usize> {
    if let Some(start) = text.strip_prefix("-----BEGIN ")
        && let Some(header_end) = start.find("PRIVATE KEY-----")
    {
        let body = &start[header_end + "PRIVATE KEY-----".len()..];
        return Some(
            body.find("-----END ")
                .and_then(|end| {
                    body[end..].find("PRIVATE KEY-----").map(|finish| {
                        text.len() - body.len() + end + finish + "PRIVATE KEY-----".len()
                    })
                })
                .unwrap_or(text.len()),
        );
    }
    None
}

fn api_key_len(text: &str) -> Option<usize> {
    if let Some(tail) = text.strip_prefix("AKIA") {
        let count = tail
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            .count();
        if count >= 16 {
            return Some(4 + count);
        }
    }
    for prefix in
        "kiana_sk_v1_ sk- AIza ghp_ gho_ ghu_ ghs_ ghr_ github_pat_".split_ascii_whitespace()
    {
        if let Some(tail) = strip_ascii_prefix(text, prefix) {
            let count = tail
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                .count();
            if count != 0 {
                return Some(prefix.len() + count);
            }
        }
    }
    None
}

fn bearer_len(text: &str) -> Option<usize> {
    let tail = strip_ascii_prefix(text, "bearer")?;
    let value = trim_inline_space(tail.strip_prefix("\\t").unwrap_or(tail));
    let len = value_len(value);
    (value.len() < tail.len() && len != 0).then_some(text.len() - value.len() + len)
}

fn keyed_replacement(text: &str, multiline: bool) -> Option<Replacement> {
    let quote = quote_prefix(text).unwrap_or("");
    let key = &text[quote.len()..];
    let key_len = key
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .count();
    let name = key.get(..key_len)?;
    let tail = key[key_len..].strip_prefix(quote)?;
    let environment = is_kiana_environment_name(name);
    if !environment && !is_sensitive_key(name) {
        return None;
    }
    let value = trim_inline_space(trim_inline_space(tail).strip_prefix(['=', ':', '/'])?);
    let value_start = text.len() - value.len();
    let quote = quote_prefix(value).unwrap_or("");
    let contents = &value[quote.len()..];
    let kind = if environment {
        Kind::Environment
    } else if bearer_len(contents).is_some() {
        Kind::Bearer
    } else if api_key_len(contents).is_some() {
        Kind::ApiKey
    } else if strip_ascii_prefix(contents, "ksh:").is_some() {
        Kind::Handle
    } else {
        Kind::Other
    };
    let header = [
        "authorization",
        "proxy-authorization",
        "proxy_authorization",
        "cookie",
    ]
    .into_iter()
    .any(|h| name.eq_ignore_ascii_case(h));
    if multiline {
        // Keep well-formed quoted values quoted, including inside JSON log records.
        let end = if let Some(close) = closing_quote(value, quote) {
            close
        } else if header && quote.is_empty() {
            value.find('\n').unwrap_or(value.len())
        } else {
            value_len(value)
        };
        return (end > quote.len()).then_some(Replacement {
            kind,
            start: value_start + quote.len(),
            end: value_start + end,
        });
    }
    let len = if header && quote.is_empty() {
        value.len()
    } else {
        value_len(value)
    };
    Some(Replacement::whole(kind, value_start + len))
}

fn is_kiana_environment_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("KIANA_HOST_TOKEN")
        || strip_ascii_prefix(name, "KIANA_MCP_").is_some_and(|suffix| !suffix.is_empty())
}

fn trim_inline_space(value: &str) -> &str {
    value.trim_start_matches(|ch: char| ch != '\n' && ch.is_whitespace())
}

fn proxy_replacement(text: &str) -> Option<Replacement> {
    let separator = ["://", r":\/\/", r":\\/\\/"]
        .into_iter()
        .find(|prefix| text.starts_with(prefix))?;
    let authority = &text[separator.len()..];
    let end = authority
        .find(|ch: char| {
            ch.is_whitespace()
                || is_cjk_punctuation(ch)
                || matches!(ch, '/' | '\\' | '?' | '#' | '"' | '<' | '>')
        })
        .unwrap_or(authority.len());
    let at = authority[..end].rfind('@')?;
    (at > 0 && &authority[..at] != REDACTED).then_some(Replacement {
        kind: Kind::Proxy,
        start: separator.len(),
        end: separator.len() + at,
    })
}

fn custom_home_replacement(
    text: &str,
    previous: Option<char>,
    at_boundary: bool,
    homes: &[(String, bool)],
) -> Option<Replacement> {
    if previous.is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')) {
        return None;
    }
    homes.iter().find_map(|(pattern, win)| {
        if *win && (!at_boundary || matches!(previous, Some('/' | '\\'))) {
            return None;
        }
        let tail = if *win {
            strip_ascii_prefix(text, pattern)
        } else {
            text.strip_prefix(pattern)
        }?;
        let ends = tail.chars().next().is_none_or(|ch| {
            ch.is_whitespace()
                || ch.is_control()
                || is_cjk_punctuation(ch)
                || matches!(
                    ch,
                    '/' | '\\' | '"' | '\'' | ',' | ';' | ':' | ')' | ']' | '}' | '>' | '?' | '#'
                )
        });
        ends.then(|| Replacement::whole(Kind::Home, pattern.len()))
    })
}

fn home_replacement(text: &str, previous: Option<char>, at_boundary: bool) -> Option<Replacement> {
    let windows = at_boundary.then(|| windows_home_user(text)).flatten();
    let user = windows.or_else(|| {
        text.strip_prefix("/home/")
            .or_else(|| text.strip_prefix("/Users/"))
    })?;
    let quote = previous.filter(|ch| matches!(ch, '"' | '\''));
    let component_end = user
        .find(|ch: char| {
            ch.is_control()
                || matches!(ch, '/' | '\\')
                || quote == Some(ch)
                || (quote.is_none() && matches!(ch, '"' | '<' | '>' | ':'))
        })
        .unwrap_or(user.len());
    let component = &user[..component_end];
    let path_continues = user[component_end..].starts_with(['/', '\\']);
    let username = if quote.is_some() || (windows.is_some() && path_continues) {
        component.trim_end()
    } else {
        let end = component
            .find(|ch: char| {
                ch.is_whitespace()
                    || is_cjk_punctuation(ch)
                    || matches!(ch, '\'' | ',' | ';' | ')' | ']' | '}' | '?' | '#')
            })
            .unwrap_or(component.len());
        &component[..end]
    };
    (!username.is_empty())
        .then(|| Replacement::whole(Kind::Home, text.len() - user.len() + username.len()))
}

fn windows_home_user(text: &str) -> Option<&str> {
    let drive = text.as_bytes().first()?;
    if !drive.is_ascii_alphabetic() {
        return None;
    }
    let root = text[1..].strip_prefix(':')?;
    let users = strip_ascii_prefix(strip_windows_separator(root)?, "users")?;
    strip_windows_separator(users)
}

fn strip_windows_separator(path: &str) -> Option<&str> {
    path.strip_prefix('/').or_else(|| {
        path.strip_prefix('\\')
            .map(|tail| tail.trim_start_matches('\\'))
    })
}

fn quote_prefix(value: &str) -> Option<&'static str> {
    ["\\\"", "\\'", "\"", "'"]
        .into_iter()
        .find(|quote| value.starts_with(quote))
}

fn closing_quote(value: &str, quote: &str) -> Option<usize> {
    let mark = *quote.as_bytes().last()?;
    let escaped = quote.len() == 2;
    let mut backslashes = 0;
    for (index, byte) in value.bytes().enumerate().skip(quote.len()) {
        if byte == mark && ((!escaped && backslashes % 2 == 0) || (escaped && backslashes % 4 == 1))
        {
            return Some(index - usize::from(escaped));
        }
        backslashes = if byte == b'\\' { backslashes + 1 } else { 0 };
    }
    None
}

fn value_len(value: &str) -> usize {
    if let Some(quote) = quote_prefix(value) {
        return closing_quote(value, quote).map_or(value.len(), |end| end + quote.len());
    }
    value
        .find(|ch: char| {
            ch.is_whitespace()
                || is_cjk_punctuation(ch)
                || matches!(ch, ',' | ';' | '\'' | '"' | '}' | ']')
        })
        .unwrap_or(value.len())
}

fn is_cjk_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '，' | '；' | '。' | '）' | '】' | '」' | '、' | '！' | '？'
    )
}

fn strip_ascii_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())?
        .eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_standalone_hosted_script_keys() {
        let raw = format!("client returned kiana_sk_v1_{}.", "aB9_".repeat(11));
        assert_eq!(redact(&raw, &[]), "client returned [redacted].");
    }

    #[test]
    fn masks_pairing_codes_in_diagnostic_lines() {
        let raw =
            "Daemon pairing code (valid for 60 seconds): sample-code\npairing code: 123456\nready";
        let expected = "Daemon pairing code (valid for 60 seconds): [redacted]\npairing code: [redacted]\nready";
        let (redacted, summary) = redact_with_summary(raw, &[]);
        assert_eq!(redacted, expected);
        assert_eq!(summary.other_credentials, 2);
        assert_eq!(redact_with_summary(expected, &[]).0, expected);
        assert_eq!(
            redact("pairing code: 123456", &[]),
            "pairing code: [redacted]"
        );
    }

    #[test]
    fn removes_refresh_credentials_and_secret_handles() {
        assert_eq!(
            redact("refresh_token=private ksh:handle:nonce", &[]),
            "[redacted] [redacted]"
        );
        assert_eq!(redact("ref_KSH:handle:nonce", &[]), "ref_[redacted]");
    }

    #[test]
    fn preserves_cjk_punctuation_after_unquoted_credentials() {
        for punctuation in ['，', '；', '。', '）', '】', '」', '、', '！', '？'] {
            assert_eq!(
                redact(
                    &format!("配置校验失败：token=sk-xyz123{punctuation}请检查配置文件"),
                    &[]
                ),
                format!("配置校验失败：[redacted]{punctuation}请检查配置文件"),
            );
        }
    }

    #[test]
    fn removes_url_userinfo_and_preserves_proxy_host_port_and_path() {
        assert_eq!(
            redact(
                "代理失败：HTTPS_PROXY=http://zhangsan:Corp%40Pass@proxy.corp.local:8080/path，请检查代理",
                &[],
            ),
            "代理失败：HTTPS_PROXY=http://[redacted]@proxy.corp.local:8080/path，请检查代理",
        );
        assert_eq!(
            redact(
                "socks5h://user:raw@pass@[::1]:8080 https://pat@example.test/repo https://example.test/@user",
                &[],
            ),
            "socks5h://[redacted]@[::1]:8080 https://[redacted]@example.test/repo https://example.test/@user",
        );
    }

    #[test]
    fn redacts_camel_case_oauth_keys_http_headers_json_escaped_proxy_and_custom_homes() {
        let payload = r#"{"accessToken":"FAKE_ACCESS_SECRET_999","x-api-key":"FAKE_ANTHROPIC_KEY_888","api_key":"FAKE_SNAKE_KEY_777"}"#;
        let (multiline, summary) = redact_with_summary(payload, &[]);
        assert_eq!(
            multiline,
            r#"{"accessToken":"[redacted]","x-api-key":"[redacted]","api_key":"[redacted]"}"#
        );
        assert_eq!(summary.other_credentials, 3);
        let single = redact(payload, &[]);
        for secret in [
            "FAKE_ACCESS_SECRET_999",
            "FAKE_ANTHROPIC_KEY_888",
            "FAKE_SNAKE_KEY_777",
        ] {
            assert!(!multiline.contains(secret), "leaked {secret}: {multiline}");
            assert!(!single.contains(secret), "leaked {secret}: {single}");
        }

        let extra = concat!(
            r#"{"refreshToken":"R1","clientSecret":"C1","idToken":"I1","sessionToken":"S1","privateKey":"P1"}"#,
            "\nX-API-Key: HEADER_KEY_1\nX-Goog-Api-Key: HEADER_GOOG_2\n",
            "Proxy-Authorization: Basic dXNlcjpwYXNz\n",
            r#"{"proxy":"https:\/\/proxyuser:proxypass@proxy.example:8443\/v1"}"#,
            "\n/opt/custom-home/work /opt/custom-home-other/work\n",
            r#"D:\Profiles\Alice\work {"win":"D:\\Profiles\\Alice\\cfg"}"#,
        );
        let (redacted, extra_summary) =
            redact_with_homes(extra, &[], &["/opt/custom-home", r"D:\Profiles\Alice"]);
        for secret in [
            "R1",
            "C1",
            "I1",
            "S1",
            "P1",
            "HEADER_KEY_1",
            "HEADER_GOOG_2",
            "dXNlcjpwYXNz",
            "proxyuser",
            "proxypass",
        ] {
            assert!(!redacted.contains(secret), "leaked {secret}: {redacted}");
        }
        assert!(redacted.contains(r"https:\/\/[redacted]@proxy.example:8443\/v1"));
        assert!(redacted.contains("~/work /opt/custom-home-other/work"));
        assert!(redacted.contains(r"~\work"));
        assert!(redacted.contains(r#"{"win":"~\\cfg"}"#));
        assert_eq!(extra_summary.proxy_credentials, 1);
        assert_eq!(extra_summary.home_paths, 3);
    }
}
