//! Display metadata for MCP media placeholders and resource links.

use serde_json::Value;

use super::super::{Audience, ContentAnnotations, ResourceLinkContent};
use super::raw_annotations;

pub(super) fn format_resource_link(link: &ResourceLinkContent, rich: bool) -> String {
    if !rich {
        return format!("{}: {}", link.name, link.uri);
    }
    format_resource_link_parts(
        &link.name,
        &link.uri,
        link.title.as_deref(),
        link.description.as_deref(),
        link.mime_type.as_deref(),
        link.size,
        link.annotations.as_ref(),
    )
}

pub(super) fn format_raw_resource_link(block: &Value, rich: bool) -> String {
    let name = kiana_json::js_string::js_string(block.get("name"));
    let uri = kiana_json::js_string::js_string(block.get("uri"));
    if !rich {
        return format!("{name}: {uri}");
    }
    format_resource_link_parts(
        &name,
        &uri,
        block.get("title").and_then(Value::as_str),
        block.get("description").and_then(Value::as_str),
        block.get("mimeType").and_then(Value::as_str),
        block.get("size").and_then(Value::as_f64),
        raw_annotations(block).as_ref(),
    )
}

fn format_resource_link_parts(
    name: &str,
    uri: &str,
    title: Option<&str>,
    description: Option<&str>,
    mime_type: Option<&str>,
    size: Option<f64>,
    annotations: Option<&ContentAnnotations>,
) -> String {
    let label = match nonempty_trimmed(title) {
        Some(title) if name.is_empty() || title == name => title.to_owned(),
        Some(title) => format!("{title} ({name})"),
        None => name.to_owned(),
    };
    let mut meta = Vec::new();
    if let Some(mime) = nonempty_trimmed(mime_type) {
        meta.push(mime.to_owned());
    }
    if let Some(size) = size.filter(|size| size.is_finite() && *size >= 0.0) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let bytes = size as u64;
        meta.push(format_byte_size(bytes));
    }
    push_annotation_meta(&mut meta, annotations);
    let mut out = format!("{label}: {uri}");
    if !meta.is_empty() {
        out.push_str(" (");
        out.push_str(&meta.join(", "));
        out.push(')');
    }
    if let Some(description) = nonempty_trimmed(description) {
        out.push_str(" — ");
        out.push_str(description);
    }
    out
}

fn nonempty_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

pub(super) fn format_audio_placeholder(
    mime_type: &str,
    data: &str,
    annotations: Option<&ContentAnnotations>,
    rich: bool,
) -> String {
    if !rich {
        return format!("[audio {mime_type} omitted]");
    }
    let mut details = Vec::new();
    if let Some(bytes) = estimated_base64_bytes(data) {
        details.push(format_byte_size(bytes));
    }
    push_annotation_meta(&mut details, annotations);
    if details.is_empty() {
        format!("[audio {mime_type} omitted]")
    } else {
        format!("[audio {mime_type} ({}) omitted]", details.join(", "))
    }
}

pub(super) fn push_annotation_meta(
    meta: &mut Vec<String>,
    annotations: Option<&ContentAnnotations>,
) {
    let Some(annotations) = annotations else {
        return;
    };
    if let Some(audience) = annotations
        .audience
        .as_ref()
        .filter(|roles| !roles.is_empty())
    {
        let roles: Vec<_> = audience
            .iter()
            .map(|role| match role {
                Audience::User => "user",
                Audience::Assistant => "assistant",
            })
            .collect();
        meta.push(format!("audience {}", roles.join("/")));
    }
    if let Some(priority) = annotations.priority.filter(|value| value.is_finite()) {
        meta.push(format!("priority {priority}"));
    }
    if let Some(modified) = nonempty_trimmed(annotations.last_modified.as_deref()) {
        meta.push(format!("modified {modified}"));
    }
}

pub(super) fn estimated_base64_bytes(data: &str) -> Option<u64> {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return None;
    }
    let non_ws = trimmed
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .count();
    if non_ws % 4 == 1 {
        return None;
    }
    let padding = trimmed
        .bytes()
        .rev()
        .filter(|byte| !byte.is_ascii_whitespace())
        .take_while(|byte| *byte == b'=')
        .count()
        .min(2);
    let decoded = ((non_ws * 3) / 4).saturating_sub(padding) as u64;
    (decoded > 0).then_some(decoded)
}

pub(super) fn format_byte_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if value < MIB {
        format!("{:.1} KiB", value / KIB)
    } else if value < GIB {
        format!("{:.1} MiB", value / MIB)
    } else {
        format!("{:.1} GiB", value / GIB)
    }
}
