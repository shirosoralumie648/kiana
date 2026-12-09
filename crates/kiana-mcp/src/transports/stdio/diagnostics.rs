//! Bounded stderr capture and recovery of a response ID from an oversized stdout frame.

use std::collections::VecDeque;
use std::fmt;

use serde::Deserializer;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::{JsonRpcErrorCodes, JsonRpcId};

use super::DEFAULT_MAX_STDERR_BYTES;

#[derive(Default)]
pub(super) struct StderrTail {
    bytes: VecDeque<u8>,
    incomplete_utf8: Vec<u8>,
}

impl StderrTail {
    /// Keep complete characters across reads and at the eviction boundary.
    pub(super) fn push(&mut self, chunk: &[u8], limit: Option<usize>) -> String {
        let mut input = std::mem::take(&mut self.incomplete_utf8);
        input.extend_from_slice(chunk);
        let mut remainder = input.as_slice();
        while let Err(error) = std::str::from_utf8(remainder) {
            let invalid = &remainder[error.valid_up_to()..];
            if let Some(length) = error.error_len() {
                remainder = &invalid[length..];
            } else {
                self.incomplete_utf8.extend_from_slice(invalid);
                break;
            }
        }
        let text = String::from_utf8_lossy(&input[..input.len() - self.incomplete_utf8.len()]);
        self.append_text(&text, limit);
        text.into_owned()
    }

    /// Flush any trailing incomplete UTF-8 bytes when the stderr stream closes.
    pub(super) fn finish(&mut self, limit: Option<usize>) -> String {
        if self.incomplete_utf8.is_empty() {
            return String::new();
        }
        let trailing = std::mem::take(&mut self.incomplete_utf8);
        let text = String::from_utf8_lossy(&trailing);
        self.append_text(&text, limit);
        text.into_owned()
    }

    fn append_text(&mut self, text: &str, limit: Option<usize>) {
        self.bytes.extend(text.bytes());
        // `Some(0)` disables truncation (preserve all captured stderr); `None` uses the 64 KiB cap.
        let max_bytes = match limit {
            Some(0) => return,
            Some(limit) => limit,
            None => DEFAULT_MAX_STDERR_BYTES,
        };
        let excess = self.bytes.len().saturating_sub(max_bytes);
        if excess != 0 {
            self.bytes.drain(..excess);
            while self.bytes.front().is_some_and(|byte| byte & 0xc0 == 0x80) {
                self.bytes.pop_front();
            }
        }
    }

    pub(super) fn text(&mut self) -> String {
        String::from_utf8_lossy(self.bytes.make_contiguous()).into_owned()
    }
}

/// Produce a clear troubleshooting error when a stdio MCP server writes non-JSON text to stdout.
///
/// Raw stdout payloads are intentionally omitted from the error string so secrets accidentally
/// printed by a server are never leaked into error logs.
pub(super) fn invalid_stdout_json(line: &str) -> McpTransportError {
    let trimmed = line.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        McpTransportError::syntax(
            "The local MCP server sent invalid JSON. Each line on stdout must contain one JSON-RPC message. Configure the server to write logs to stderr and check its stdout framing.",
        )
    } else {
        McpTransportError::syntax(
            "The local MCP server sent invalid JSON (plain text on stdout). Each line on stdout must contain one JSON-RPC message. Configure the server to write logs to stderr and check its stdout framing.",
        )
    }
}

pub(super) fn oversized_stdout(
    prefix: &[u8],
    remainder: &[u8],
    limit: usize,
) -> (McpTransportError, Option<Value>) {
    let message = format!(
        "MCP stdio message exceeds {limit} bytes. Reduce the tool output, compress large files or screenshots, or increase max_message_bytes for this server."
    );
    // The limit can be smaller than the JSON-RPC envelope. Examine a small, bounded
    // prefix across both buffers without allocating the discarded stdout line.
    const MAX_ENVELOPE_BYTES: usize = 4096;
    let prefix = &prefix[..prefix.len().min(MAX_ENVELOPE_BYTES)];
    let remainder = &remainder[..remainder.len().min(MAX_ENVELOPE_BYTES - prefix.len())];
    let input = [prefix, remainder].concat();
    let mut found = None;
    let _ = serde_json::Deserializer::from_slice(&input)
        .deserialize_map(ResponsePrefix { found: &mut found });
    let response = found.map(|id| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": JsonRpcErrorCodes::INTERNAL_ERROR, "message": message},
        })
    });
    (McpTransportError::new(message), response)
}

struct ResponsePrefix<'a> {
    found: &'a mut Option<JsonRpcId>,
}

impl<'de> Visitor<'de> for ResponsePrefix<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON-RPC response object")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut id = None;
        let mut response_field = false;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "method" => {
                    *self.found = None;
                    return Ok(());
                }
                "id" => id = map.next_value()?,
                "result" | "error" => {
                    if id.is_some() {
                        *self.found = id;
                        return Ok(());
                    }
                    response_field = true;
                    map.next_value::<IgnoredAny>()?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            if response_field && id.is_some() {
                *self.found = id;
                return Ok(());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::StderrTail;

    #[test]
    fn stderr_preserves_characters_across_reads_and_tail_eviction() {
        let mut tail = StderrTail::default();
        let incoming = "甲乙丙".as_bytes();
        assert_eq!(tail.push(&incoming[..4], Some(7)), "甲");
        assert_eq!(tail.push(&incoming[4..], Some(7)), "乙丙");
        assert_eq!(tail.text(), "乙丙");
        assert_eq!(tail.finish(Some(7)), "");
    }
}
