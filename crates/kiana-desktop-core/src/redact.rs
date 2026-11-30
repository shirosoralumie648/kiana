const REDACTED: &str = "[redacted]";
const KEYS: &[&str] = &[
    "kiana_host_token",
    "password",
    "passwd",
    "secret",
    "api_key",
    "api-key",
    "access_token",
    "access-token",
    "client_secret",
    "client-secret",
    "token",
    "authorization",
    "cookie",
];

/// 清理诊断文本，并保护调用者提供的机密值。
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let env = std::env::var("KIANA_HOST_TOKEN").ok();
    let mut secrets: Vec<_> = secrets
        .iter()
        .copied()
        .chain(env.as_deref())
        .filter(|s| !s.is_empty())
        .collect();
    let mut raw = text.to_owned();
    for secret in secrets
        .iter()
        .filter(|secret| secret.chars().any(char::is_control))
    {
        raw = raw.replace(secret, REDACTED);
    }
    let clean = strip_controls(&raw);
    secrets.sort_unstable_by_key(|secret| std::cmp::Reverse(secret.len()));
    let mut output = String::with_capacity(clean.len());
    let mut rest = clean.as_str();
    let mut prev_word = false;
    while let Some(ch) = rest.chars().next() {
        let explicit_len = secrets
            .iter()
            .find(|secret| rest.starts_with(**secret))
            .map(|secret| secret.len());
        let pattern_len = if prev_word {
            None
        } else {
            credential_len(rest)
        };
        let length = explicit_len.max(pattern_len);
        if let Some(len) = length {
            output.push_str(REDACTED);
            rest = &rest[len..];
            prev_word = false;
        } else {
            output.push(ch);
            rest = &rest[ch.len_utf8()..];
            prev_word = ch.is_ascii_alphanumeric() || ch == '_';
        }
    }
    output
}

fn credential_len(text: &str) -> Option<usize> {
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
    if let Some(tail) = text.strip_prefix("AKIA") {
        let count = tail
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            .count();
        if count >= 16 {
            return Some(4 + count);
        }
    }
    for prefix in ["sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"] {
        if let Some(tail) = strip_ascii_prefix(text, prefix) {
            let count = tail
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                .count();
            if count >= if prefix == "sk-" { 4 } else { 1 } {
                return Some(prefix.len() + count);
            }
        }
    }
    if let Some(tail) = strip_ascii_prefix(text, "bearer") {
        let value = tail.trim_start();
        if value.len() < tail.len() && !value.is_empty() {
            return Some(text.len() - value.len() + value_len(value));
        }
    }
    let key = text.strip_prefix(['"', '\'']).unwrap_or(text);
    for name in KEYS {
        if let Some(tail) = strip_ascii_prefix(key, name) {
            let tail = if key.len() == text.len() {
                tail
            } else {
                let Some(tail) = tail.strip_prefix(text.chars().next().unwrap()) else {
                    continue;
                };
                tail
            };
            if let Some(value) = tail.trim_start().strip_prefix(['=', ':', '/']) {
                let value = value.trim_start();
                let len = if matches!(*name, "authorization" | "cookie") {
                    value.len()
                } else {
                    value_len(value)
                };
                return Some(text.len() - value.len() + len);
            }
        }
    }
    None
}

fn value_len(value: &str) -> usize {
    if value.starts_with(['"', '\'']) {
        let quote = value.as_bytes()[0];
        let mut escaped = false;
        for (index, byte) in value.bytes().enumerate().skip(1) {
            if byte == quote && !escaped {
                return index + 1;
            }
            escaped = byte == b'\\' && !escaped;
        }
        return value.len();
    }
    value
        .find(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | '\'' | '"' | '}' | ']'))
        .unwrap_or(value.len())
}

fn strip_ascii_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())?
        .eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

pub(crate) fn strip_controls(text: &str) -> String {
    let mut chars = text.chars().peekable();
    let mut clean = String::with_capacity(text.len());
    while let Some(ch) = chars.next() {
        let escape = if ch == '\x1b' {
            match chars.next_if(|ch| matches!(ch, '[' | ']' | 'P' | 'X' | '^' | '_')) {
                Some('[') => '\u{009b}',
                Some(']') => '\u{009d}',
                Some(_) => '\u{0090}',
                None => {
                    while chars.next_if(|ch| (' '..='/').contains(ch)).is_some() {}
                    chars.next_if(|ch| ('0'..='~').contains(ch));
                    continue;
                }
            }
        } else {
            ch
        };
        match escape {
            '\u{009b}' => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            '\u{0090}' | '\u{0098}' | '\u{009d}' | '\u{009e}' | '\u{009f}' => {
                let mut escaped = false;
                for next in chars.by_ref() {
                    if next == '\u{009c}'
                        || (escape == '\u{009d}' && next == '\x07')
                        || (escaped && next == '\\')
                    {
                        break;
                    }
                    escaped = next == '\x1b';
                }
            }
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => {}
            '\t' | '\r' | '\n' | '\x0b' | '\x0c' => clean.push(' '),
            ch if ch.is_control() => {}
            ch => clean.push(ch),
        }
    }
    clean
}
