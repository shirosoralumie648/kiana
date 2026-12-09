//! Sanitizes control-plane display text and projects data that may be shown to clients.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::manifest;

const REDACTED: &str = "[redacted]";

/// Clean external display text and redact explicit secrets supplied by the caller.
pub fn sanitize_text(text: &str, secrets: &[&str]) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => match chars.next_if(|c| matches!(c, '[' | ']' | 'P' | '^' | '_' | 'X')) {
                Some('[') => skip_csi(&mut chars),
                Some(']') => skip_control_string(&mut chars, true),
                Some(_) => skip_control_string(&mut chars, false),
                None => {
                    while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
                    chars.next_if(|c| ('0'..='~').contains(c));
                }
            },
            '\u{009b}' => skip_csi(&mut chars),
            '\u{009d}' => skip_control_string(&mut chars, true),
            '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}' => {
                skip_control_string(&mut chars, false);
            }
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => {}
            ch if ch.is_control() => {}
            ch => clean.push(ch),
        }
    }
    // Longest first so a short secret cannot leave a longer one's suffix visible.
    let mut secrets: Vec<_> = secrets.iter().copied().filter(|s| !s.is_empty()).collect();
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    let mut output = String::with_capacity(clean.len());
    let mut rest = clean.as_str();
    let mut boundary = true;
    while !rest.is_empty() {
        if let Some(secret) = secrets.iter().find(|secret| rest.starts_with(**secret)) {
            output.push_str(REDACTED);
            rest = &rest[secret.len()..];
            boundary = false;
        } else if let Some(len) = boundary.then(|| credential_len(rest)).flatten() {
            output.push_str(REDACTED);
            rest = &rest[len..];
            boundary = false;
        } else {
            let ch = rest.chars().next().expect("nonempty text");
            output.push(ch);
            rest = &rest[ch.len_utf8()..];
            boundary = !ch.is_ascii_alphanumeric() && !matches!(ch, '_' | '-');
        }
    }
    output
}

fn credential_len(text: &str) -> Option<usize> {
    let prefix = [
        "authorization:",
        "bearer ",
        "api_key=",
        "api_key:",
        "access_token=",
        "refresh_token=",
        "token=",
        "token:",
        "password=",
        "password:",
        "secret=",
        "secret:",
        "sk-",
        "ghp_",
        "github_pat_",
        "ksh:",
    ]
    .into_iter()
    .find(|prefix| {
        text.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    })?;
    let tail = &text[prefix.len()..];
    let tail = tail.trim_start();
    if let Some(quote) = tail.chars().next().filter(|ch| matches!(ch, '\'' | '"')) {
        return Some(
            text.len() - tail.len() + tail[1..].find(quote).map_or(tail.len(), |end| end + 2),
        );
    }
    let end = tail
        .find(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | '\'' | '"' | '}' | ']'))
        .unwrap_or(tail.len());
    if prefix == "authorization:" {
        return Some(text.find(['\n', '\r']).unwrap_or(text.len()));
    }
    if prefix == "sk-" && end < 12 {
        return None;
    }
    Some(text.len() - tail.len() + end)
}

fn skip_csi(chars: &mut impl Iterator<Item = char>) {
    for ch in chars {
        if ('@'..='~').contains(&ch) {
            break;
        }
    }
}

fn skip_control_string(chars: &mut impl Iterator<Item = char>, allow_bell: bool) {
    let mut escaped = false;
    for ch in chars {
        if ch == '\u{009c}' || (allow_bell && ch == '\x07') || (escaped && ch == '\\') {
            break;
        }
        escaped = ch == '\x1b';
    }
}

/// Recursively removes sensitive values and unsafe display content from a JSON value.
pub fn sanitize_display(value: &mut Value, secrets: &[&str]) {
    match value {
        Value::String(text) => *text = sanitize_text(text, secrets),
        Value::Array(items) => {
            for item in items {
                sanitize_display(item, secrets);
            }
        }
        Value::Object(object) => {
            object.retain(|key, _| {
                !sensitive_field(key) && !is_color_field(key) && sanitize_text(key, secrets) == *key
            });
            for value in object.values_mut() {
                sanitize_display(value, secrets);
            }
        }
        _ => {}
    }
}

fn sensitive_field(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "authorization"
            | "cookie"
            | "set_cookie"
            | "password"
            | "secret"
            | "secret_value"
            | "api_key"
            | "access_token"
            | "refresh_token"
            | "token"
            | "client_secret"
            | "pairing_code"
            | "private_key"
    ) || name.ends_with("_token")
        || name.ends_with("_secret")
}

/// Identifies keys treated as client-side color metadata.
pub fn is_color_field(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.split('_')
        .any(|part| matches!(part, "color" | "colour" | "hex" | "rgb" | "rgba"))
        || name.ends_with("color")
        || name.ends_with("colour")
}

/// Reports whether a JSON value contains any color metadata keys.
pub fn has_no_color_fields(value: &Value) -> bool {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Array(items) => pending.extend(items),
            Value::Object(fields) => {
                if fields.keys().any(|key| is_color_field(key)) {
                    return false;
                }
                pending.extend(fields.values());
            }
            _ => {}
        }
    }
    true
}

/// Resolves a wire enum value to a manifest-backed localization key.
pub fn message_key(enum_name: &str, value: &str) -> &'static str {
    manifest()["message_keys"][enum_name][value]
        .as_str()
        .unwrap_or("state.unsupported")
}

wire_enum!("Outcome of resolving a desktop deep link.", LinkResolution {
    Valid => "Valid",
    Superseded => "Superseded",
    Expired => "Expired",
    Forbidden => "Forbidden",
    NotFound => "NotFound",
});

/// Parsed desktop navigation target and optional projection version information.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeepLink {
    pub work_uid: String,
    pub run_id: String,
    pub notification_id: Option<String>,
    pub attention_id: Option<String>,
    pub version: Option<String>,
    pub as_of_seq: Option<u64>,
}

const MAX_LINK_BYTES: usize = 2048;
const MAX_LINK_COMPONENT: usize = 128;

/// A valid link can preselect a view. The caller resolves access and freshness.
pub fn resolve_link(
    raw: &str,
    lookup: impl FnOnce(&DeepLink) -> LinkResolution,
) -> (LinkResolution, Option<DeepLink>) {
    let Some(link) = parse_link(raw) else {
        return (LinkResolution::NotFound, None);
    };
    let resolution = lookup(&link);
    let preselection = (resolution == LinkResolution::Valid).then_some(link);
    (resolution, preselection)
}

fn parse_link(raw: &str) -> Option<DeepLink> {
    if raw.len() > MAX_LINK_BYTES {
        return None;
    }
    let uri = raw.strip_prefix("kiana://w/")?;
    let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
    let (work_uid, run_id) = path.split_once("/r/")?;
    if !link_component(work_uid) || !link_component(run_id) {
        return None;
    }
    let mut link = DeepLink {
        work_uid: work_uid.into(),
        run_id: run_id.into(),
        notification_id: None,
        attention_id: None,
        version: None,
        as_of_seq: None,
    };
    let mut seen = HashSet::new();
    for pair in query.split('&').filter(|_| !query.is_empty()) {
        let (key, value) = pair.split_once('=')?;
        if !seen.insert(key) || (!value.is_empty() && !link_component(value)) {
            return None;
        }
        let value = (!value.is_empty()).then_some(value);
        match key {
            "n" => link.notification_id = value.map(str::to_owned),
            "a" => link.attention_id = value.map(str::to_owned),
            "v" => link.version = value.map(str::to_owned),
            "as_of" => {
                if let Some(value) = value {
                    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
                        return None;
                    }
                    let seq: u64 = value.parse().ok()?;
                    if seq > super::MAX_SAFE_SEQ {
                        return None;
                    }
                    link.as_of_seq = Some(seq);
                }
            }
            _ => return None,
        }
    }
    Some(link)
}

fn link_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_LINK_COMPONENT
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
