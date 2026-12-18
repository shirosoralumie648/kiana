//! Checks share a bounded file descriptor. json-exact compares JSON spelling
//! without insignificant whitespace, preserving key order and number precision.
//! Parsing into a map first could erase duplicate keys or round large integers.
use super::{ACCEPTANCE_READ_CAP_BYTES, AcceptanceLeaf, bound_detail, read_bounded};
use std::fs::File;

/// Parse this form before inspecting CSV markers or path characters. A JSON
/// string can contain any of them. Malformed expectations stay unverified.
pub(crate) fn exact_spec(criterion: &str) -> Option<Result<(&str, &str), &'static str>> {
    const EXACT: &str = " json-exact:";
    let rest = super::strip_prefix_ci(criterion, "file:")?.trim();
    let lower = rest.to_ascii_lowercase();
    let i = lower.find(EXACT)?;
    if lower[..i].contains(" csv-columns:") || lower[..i].contains(":col=") {
        return None;
    }
    let expected = &rest[i + EXACT.len()..];
    if criterion.chars().count() > 512 || !complete(expected) {
        return Some(Err(
            "json-exact needs a complete JSON literal and a criterion of at most 512 characters",
        ));
    }
    Some(Ok((rest[..i].trim(), expected)))
}

fn complete(text: &str) -> bool {
    kiana_json::classify_json_prefix(text) == kiana_json::JsonPrefixState::Complete
}

fn significant(text: &str) -> impl Iterator<Item = u8> + '_ {
    let mut quoted = false;
    let mut escaped = false;
    text.bytes().filter(move |&b| {
        if escaped {
            escaped = false;
        } else if quoted && b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            quoted = !quoted;
        }
        quoted || !matches!(b, b' ' | b'\t' | b'\n' | b'\r')
    })
}

pub(super) fn evaluate(
    file: &mut File,
    size: u64,
    expected: Option<&str>,
    leaf: &mut AcceptanceLeaf,
) {
    if size > ACCEPTANCE_READ_CAP_BYTES {
        leaf.detail =
            format!("file is {size} bytes, above the {ACCEPTANCE_READ_CAP_BYTES} byte read cap");
        return;
    }
    let Some(bytes) = read_bounded(file) else {
        leaf.detail = "could not read file".to_string();
        return;
    };
    leaf.checked = true;
    let Ok(text) = std::str::from_utf8(&bytes) else {
        leaf.detail = "invalid UTF-8 JSON syntax".to_string();
        return;
    };
    if let Some(expected) = expected {
        leaf.holds = complete(text) && significant(text).eq(significant(expected));
        leaf.detail = if leaf.holds {
            "JSON matches the expected literal".into()
        } else {
            "JSON does not match the expected literal".into()
        };
        return;
    }
    // kiana-json 复刻 V8 的接受范围（1e400、任意深度、孤立代理项）；但它的
    // 文档级特例不是 JSON 文档，要显式拒绝。
    if matches!(
        text.trim(),
        "undefined" | "Infinity" | "NaN" | "[object Object]"
    ) {
        leaf.holds = false;
        leaf.detail = "invalid JSON syntax".to_string();
        return;
    }
    match kiana_json::parse(text) {
        Ok(_) => {
            leaf.holds = true;
            leaf.detail = "valid JSON".to_string();
        }
        Err(error) => {
            leaf.holds = false;
            leaf.detail = format!("invalid JSON: {}", bound_detail(&error.to_string(), 160));
        }
    }
}
