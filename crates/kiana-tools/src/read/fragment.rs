//! 截断行只读片段：`byteStart`/`byteEnd` 参数解析与片段渲染。

use std::ops::Range;

use super::text::{Request, text_blocks};
use super::*;

/// 命中位置左右各展示的上下文字节数。
const FRAGMENT_CONTEXT_BYTES: usize = 200;

/// 解析 `previewVersion` 与 `byteStart`/`byteEnd`。
pub(super) struct PreviewRequest {
    pub(super) preview_version: Option<u64>,
    pub(super) byte_range: Option<Range<usize>>,
}

pub(super) fn parse_preview_request(
    raw_params: &JsonValue,
    remote: bool,
    local_ranges: bool,
) -> Result<PreviewRequest, ToolOperationError> {
    let start_value = raw_params.get("byteStart");
    let end_value = raw_params.get("byteEnd");
    if start_value.is_none() && end_value.is_none() {
        let preview_version = match raw_params.get("previewVersion") {
            None => None,
            Some(value) => Some(parse_preview_version(value, local_ranges, raw_params)?),
        };
        return Ok(PreviewRequest {
            preview_version,
            byte_range: None,
        });
    }
    let (Some(start_value), Some(end_value)) = (start_value, end_value) else {
        return Err(invalid_byte_range(
            "byteStart and byteEnd must be provided together.",
        ));
    };
    if remote {
        return Err(invalid_byte_range(
            "byteStart and byteEnd are only supported for local files.",
        ));
    }
    let parse_bound =
        |value: &JsonValue| -> Option<usize> { usize::try_from(value.as_u64()?).ok() };
    let (Some(start), Some(end)) = (parse_bound(start_value), parse_bound(end_value)) else {
        return Err(invalid_byte_range(
            "byteStart and byteEnd must be non-negative integers.",
        ));
    };
    if start > end {
        return Err(invalid_byte_range(
            "byteStart must be less than or equal to byteEnd.",
        ));
    }
    let offset_ok = raw_params
        .get("offset")
        .and_then(JsonValue::as_u64)
        .is_some_and(|value| value > 0);
    let limit_ok = raw_params.get("limit").and_then(JsonValue::as_u64) == Some(1);
    if !offset_ok || !limit_ok {
        return Err(invalid_byte_range(
            "byteStart and byteEnd require a positive integer offset and limit=1.",
        ));
    }
    let preview_version = match raw_params.get("previewVersion") {
        None => None,
        Some(value) => Some(parse_byte_range_version(value)?),
    };
    Ok(PreviewRequest {
        preview_version,
        byte_range: Some(start..end),
    })
}

fn parse_preview_version(
    value: &JsonValue,
    local_ranges: bool,
    raw_params: &JsonValue,
) -> Result<u64, ToolOperationError> {
    let version = value
        .as_str()
        .filter(|version| version.len() == 16)
        .and_then(|version| u64::from_str_radix(version, 16).ok());
    let valid_range = ["offset", "limit"].iter().all(|key| {
        raw_params
            .get(key)
            .and_then(JsonValue::as_u64)
            .is_some_and(|n| n > 0)
    });
    match version {
        Some(version) if local_ranges && valid_range => Ok(version),
        _ => Err(ToolOperationError::with_code(
            "invalid_preview_range",
            "Use a local Rust preview version with positive integer offset and limit.",
        )),
    }
}

fn parse_byte_range_version(value: &JsonValue) -> Result<u64, ToolOperationError> {
    value
        .as_str()
        .filter(|version| version.len() == 16)
        .and_then(|version| u64::from_str_radix(version, 16).ok())
        .ok_or_else(|| {
            ToolOperationError::with_code(
                "invalid_preview_range",
                "Use previewVersion from a byte range hint with positive integer offset, limit=1, byteStart, and byteEnd.",
            )
        })
}

fn invalid_byte_range(message: &str) -> ToolOperationError {
    ToolOperationError::with_code("invalid_byte_range", message)
}

/// 渲染选中行的一个字节片段：版本校验按该行解码后的 UTF-8 正文计算；不记录
/// `read_state`，因此既不算完整读过该行，也不会触发 unchanged stub。
pub(super) fn render_fragment(
    request: &Request<'_>,
    text_content: &str,
    encoding: crate::encoding::DetectedEncoding,
    byte_range: &Range<usize>,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    let mut all_lines: Vec<&str> = text_content.split('\n').collect();
    let has_implicit_last_line = request.settings.line_numbers && text_content.ends_with('\n');
    if has_implicit_last_line {
        all_lines.pop();
    }
    let selected = request.bounds(all_lines.len())?;
    let line = all_lines[selected.start];
    let line = line.strip_suffix('\r').unwrap_or(line);
    let version = fingerprint_bytes(line.as_bytes());
    if let Err(error) = request.verify_preview(Some(version)) {
        return Ok(read_failure(error));
    }
    let line_len = line.len();
    let requested_start = byte_range.start.min(line_len);
    let requested_end = byte_range.end.min(line_len).max(requested_start);
    let hit_start = line.floor_char_boundary(requested_start);
    let hit_end = line.ceil_char_boundary(requested_end);
    let window_start = hit_start.saturating_sub(FRAGMENT_CONTEXT_BYTES);
    let window_end = hit_end.saturating_add(FRAGMENT_CONTEXT_BYTES).min(line_len);
    let shown_start = line.floor_char_boundary(window_start);
    let mut shown_end = line.ceil_char_boundary(window_end);
    let max_fragment_bytes = request.output_bytes().max(256);
    if shown_end.saturating_sub(shown_start) > max_fragment_bytes {
        shown_end =
            line.floor_char_boundary(shown_start.saturating_add(max_fragment_bytes).min(line_len));
    }
    let left_truncated = shown_start > 0;
    let right_truncated = shown_end < line_len;
    let mut output = format!(
        "{}:{} [bytes {}..{} of {}; hit {}..{}; left truncated={}, right truncated={}]\n{}",
        request.path,
        selected.start + 1,
        shown_start,
        shown_end,
        line_len,
        hit_start,
        hit_end,
        left_truncated,
        right_truncated,
        &line[shown_start..shown_end]
    );
    if let Some(note) = encoding.read_note() {
        output.push_str(&note);
    }
    Ok(read_success(text_blocks(output), None))
}
