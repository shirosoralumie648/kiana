//! 限制导出失败详情的大小，向查询方保留最近的诊断，避免错误消息无限累积。

use http_body_util::BodyExt;
use indexmap::IndexMap;
use reqwest::Url;

use crate::privacy_pipelines::{REDACTED, scrub_text};

use super::{OtlpProtocol, OtlpSignal};

const MAX_DETAIL_BYTES: usize = 4096;
const MAX_DETAIL_CHARS: usize = 200;

#[derive(Default)]
pub(super) struct ExportErrors(Vec<(OtlpSignal, String)>);

impl ExportErrors {
    pub(super) fn record(&mut self, signal: OtlpSignal, error: Option<&str>) {
        self.0.retain(|(previous, _)| *previous != signal);
        if let Some(error) = error {
            self.0.push((signal, error.to_owned()));
        }
    }

    pub(super) fn latest(&self) -> Option<String> {
        self.0.last().map(|(_, error)| error.clone())
    }
}

pub(super) fn collector_target(url: &Url, headers: &IndexMap<String, String>) -> Option<String> {
    let host = url.host_str()?;
    let port = url
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    let target = format!("{host}{port}{}", url.path());
    let end = target.len().min(MAX_DETAIL_BYTES);
    detail_preview(&target.as_bytes()[..end], end < target.len(), headers)
}

pub(super) async fn http_body_detail(
    mut body: reqwest::Body,
    headers: &IndexMap<String, String>,
) -> Option<String> {
    let mut sample = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else {
            return detail_preview(&sample, true, headers);
        };
        if let Ok(chunk) = frame.into_data() {
            let len = chunk.len().min(MAX_DETAIL_BYTES - sample.len());
            sample.extend_from_slice(&chunk[..len]);
            if len < chunk.len() {
                return detail_preview(&sample, true, headers);
            }
        }
    }
    detail_preview(&sample, false, headers)
}

pub(super) fn grpc_message(input: &[u8], headers: &IndexMap<String, String>) -> Option<String> {
    // grpc-message uses percent-escaped UTF-8. '+' is an ordinary character.
    let mut cursor = 0;
    let mut decoded = Vec::with_capacity(input.len().min(MAX_DETAIL_BYTES));
    while cursor < input.len() && decoded.len() < MAX_DETAIL_BYTES {
        if input[cursor] == b'%'
            && let Some([high, low]) = input.get(cursor + 1..cursor + 3)
            && let (Some(high), Some(low)) = (
                char::from(*high).to_digit(16),
                char::from(*low).to_digit(16),
            )
        {
            decoded.push((high * 16 + low) as u8);
            cursor += 3;
        } else {
            decoded.push(input[cursor]);
            cursor += 1;
        }
    }
    detail_preview(&decoded, cursor < input.len(), headers)
}

fn detail_preview(
    input: &[u8],
    incomplete: bool,
    headers: &IndexMap<String, String>,
) -> Option<String> {
    // A partial UTF-8 character at the read limit is not part of the visible
    // credential prefix. Remove it before comparing against configured values.
    let input = match std::str::from_utf8(input) {
        Err(error) if incomplete && error.error_len().is_none() => &input[..error.valid_up_to()],
        _ => input,
    };
    let input = String::from_utf8_lossy(input);
    let mut text = redact_echoed_headers(&input, incomplete, headers);
    scrub_text(&mut text, true);
    let text = text.replace(char::is_control, " ");
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if incomplete || text.chars().count() > MAX_DETAIL_CHARS {
        let mut preview: String = text.chars().take(MAX_DETAIL_CHARS - 1).collect();
        preview.push('…');
        Some(preview)
    } else {
        Some(text.to_owned())
    }
}

fn redact_echoed_headers(
    text: &str,
    incomplete: bool,
    headers: &IndexMap<String, String>,
) -> String {
    // Mark ranges on the original text so overlapping header values are covered
    // and no subsequent match rewrites a redaction marker.
    let mut masked = vec![false; text.len()];
    for raw in headers.values() {
        let value = raw.trim();
        let credential = value.split_once(' ').and_then(|(scheme, data)| {
            (scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic"))
                .then(|| data.trim())
        });
        for value in std::iter::once(value)
            .chain(credential)
            .filter(|value| !value.is_empty())
        {
            for (start, _) in text.match_indices(value) {
                masked[start..start + value.len()].fill(true);
            }
            // If the read ended inside a configured value, hide its visible prefix.
            if incomplete
                && let Some((start, _)) = text.char_indices().find(|&(start, _)| {
                    let suffix = &text[start..];
                    suffix.len() < value.len() && value.starts_with(suffix)
                })
            {
                masked[start..].fill(true);
            }
        }
    }
    let mut redacted = String::with_capacity(text.len());
    let mut in_match = false;
    for (index, ch) in text.char_indices() {
        if !masked[index] {
            redacted.push(ch);
        } else if !in_match {
            redacted.push_str(REDACTED);
        }
        in_match = masked[index];
    }
    redacted
}

const AUTH_HINT: &str = "Check the collector credentials and OTEL_EXPORTER_OTLP_HEADERS or the signal-specific headers.";
const GRPC_ROUTE_HINT: &str =
    "Check the OTLP/gRPC port, service path and signals supported by the collector.";

pub(super) fn http_hint(status: u16, signal: OtlpSignal, protocol: OtlpProtocol) -> Option<String> {
    Some(match status {
        400 | 415 => "Check that the collector accepts the configured OTLP protocol.".into(),
        401 | 403 => AUTH_HINT.into(),
        404 if protocol == OtlpProtocol::Grpc => GRPC_ROUTE_HINT.into(),
        404 => format!(
            "Check the collector endpoint and its OTLP/HTTP /v1/{} path, or use the collector's documented signal path.",
            signal.as_str()
        ),
        413 => "Check the collector request size limit and reduce the export batch or captured content.".into(),
        429 | 502 | 503 | 504 => "Check collector availability, capacity and rate limits.".into(),
        500 => "Check the collector logs for the server-side failure.".into(),
        _ => return None,
    })
}

pub(super) const fn grpc_hint(code: u8) -> Option<&'static str> {
    Some(match code {
        3 => "Check that the collector accepts OTLP/gRPC and supports this signal.",
        4 => "Check collector latency and the configured OTLP timeout.",
        5 | 12 => GRPC_ROUTE_HINT,
        7 | 16 => AUTH_HINT,
        8 => "Check collector rate limits and export batch size.",
        13 => "Check the collector logs for the server-side failure.",
        14 => "Check that the collector is reachable on its OTLP/gRPC port.",
        _ => return None,
    })
}

pub(super) fn append_context(message: &mut String, detail: Option<String>, hint: Option<&str>) {
    if let Some(detail) = detail {
        message.push_str(". Collector response: ");
        message.push_str(&detail);
    }
    if let Some(hint) = hint {
        message.push_str(". Hint: ");
        message.push_str(hint);
    }
}

#[cfg(test)]
mod tests;
