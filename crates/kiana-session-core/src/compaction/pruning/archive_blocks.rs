//! Human-readable text projection of a historic tool result. Images are never stored here.
use kiana_ai::types::{ToolResultMessage, UserContentBlock};
use kiana_core::artifact_store::{redact_secrets, secret_pattern_spans};

pub(super) fn archive_text(result: &ToolResultMessage) -> String {
    if result.content.len() <= 1 {
        return super::messages::tool_result_text(result);
    }
    let joined: String = result
        .content
        .iter()
        .filter_map(|item| match item {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (start, end) in secret_pattern_spans(&joined) {
        if let Some(last) = spans.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            spans.push((start, end));
        }
    }
    let mut out = String::from("[history blocks v1; images omitted and not archived]\n");
    if result
        .details
        .as_ref()
        .is_some_and(|v| v["allTextOmitted"] == true)
    {
        let reference = result
            .details
            .as_ref()
            .and_then(|v| v["outputArchive"]["uri"].as_str())
            .filter(|uri| uri.len() <= 160)
            .filter(|uri| {
                uri.strip_prefix("artifact://").is_some_and(|id| {
                    !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                })
            });
        if let Some(uri) = reference {
            out.push_str(&format!("[original text reference (unverified): {uri}]\n"));
        } else {
            out.push_str("[original text omitted; no valid reference supplied]\n");
        }
    }
    let mut offset = 0;
    let mut span_index = 0;
    for (index, item) in result.content.iter().enumerate() {
        match item {
            UserContentBlock::Image(_) => {
                out.push_str(&format!("[image block {index}: omitted]\n"))
            }
            UserContentBlock::Text(text) => {
                let end = offset + text.text.len();
                let mut cursor = offset;
                let mut safe = String::new();
                while span_index < spans.len() && spans[span_index].1 <= offset {
                    span_index += 1;
                }
                for &(start, stop) in &spans[span_index..] {
                    if start >= end {
                        break;
                    }
                    let start = start.max(cursor).max(offset);
                    safe.push_str(&joined[cursor..start]);
                    safe.push_str("[REDACTED]");
                    cursor = stop.min(end);
                }
                safe.push_str(&joined[cursor..end]);
                let (safe, _) = redact_secrets(&safe);
                out.push_str(&format!("[text block {index}, {} bytes]\n", safe.len()));
                out.push_str(&safe);
                out.push('\n');
                offset = end;
            }
        }
    }
    out
}
