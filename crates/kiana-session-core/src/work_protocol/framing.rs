//! Encodes and parses bounded, newline-delimited v3 protocol frames.

use kiana_json::js_object::stringify;
use serde::Serialize;
use serde_json::Value;

use super::{TRANSPORT_VERSION, errors::ErrorCode};

/// Maximum number of bytes accepted in a single input record.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// Incremental JSONL parser. After an overlong line, discard through LF.
/// A connection owner may close immediately on the first overlong-line error.
#[derive(Default)]
pub struct FramingParser {
    line: Vec<u8>,
    discarding: bool,
}

impl FramingParser {
    /// Consumes input bytes and returns completed records or validation errors.
    pub fn push(&mut self, input: &[u8]) -> Vec<Result<Value, ErrorCode>> {
        let mut frames = Vec::new();
        for segment in input.split_inclusive(|&byte| byte == b'\n') {
            let complete = segment.last() == Some(&b'\n');
            if !self.discarding {
                let bytes = &segment[..segment.len() - usize::from(complete)];
                let len = self.line.len().saturating_add(bytes.len());
                let cr = bytes.last().or_else(|| self.line.last()) == Some(&b'\r');
                if len > MAX_LINE_BYTES + usize::from(cr) {
                    frames.push(Err(ErrorCode::LineTooLong));
                    self.line.clear();
                    self.discarding = true;
                } else {
                    self.line.extend_from_slice(bytes);
                    if complete {
                        let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
                        if !line.is_empty() {
                            frames.push(parse_line(line));
                        }
                        self.line.clear();
                    }
                }
            }
            if complete {
                self.discarding = false;
            }
        }
        frames
    }

    /// Signals end of input and rejects an unfinished record.
    pub fn finish(&mut self) -> Result<(), ErrorCode> {
        self.discarding = false;
        if self.line.is_empty() {
            return Ok(());
        }
        self.line.clear();
        Err(ErrorCode::InvalidParams)
    }
}

fn parse_line(line: &[u8]) -> Result<Value, ErrorCode> {
    let text = std::str::from_utf8(line).map_err(|_| ErrorCode::InvalidParams)?;
    let value: Value = serde_json::from_str(text).map_err(|_| ErrorCode::InvalidParams)?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(ErrorCode::InvalidParams)
    }
}

/// Serializes one frame subject to the protocol's line-length limit.
pub fn encode_frame(frame: &impl Serialize) -> Result<String, ErrorCode> {
    let value = serde_json::to_value(frame).map_err(|_| ErrorCode::InvalidParams)?;
    if value.get("v").is_some_and(|v| v != TRANSPORT_VERSION) {
        return Err(ErrorCode::UnsupportedSchema);
    }
    if !value.is_object() || !super::sanitize::has_no_color_fields(&value) {
        return Err(ErrorCode::InvalidParams);
    }
    let mut line = stringify(&value);
    if line.len() > MAX_LINE_BYTES {
        return Err(ErrorCode::LineTooLong);
    }
    line.push('\n');
    Ok(line)
}

/// Encode a display projection built from external data using the caller's
/// known secret values. Token exchange requests use `encode_frame` directly.
pub fn encode_display_frame(frame: &impl Serialize, secrets: &[&str]) -> Result<String, ErrorCode> {
    let mut value = serde_json::to_value(frame).map_err(|_| ErrorCode::InvalidParams)?;
    super::sanitize::sanitize_display(&mut value, secrets);
    encode_frame(&value)
}
