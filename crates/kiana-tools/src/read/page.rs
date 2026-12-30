//! Bounded UTF-8 output and streaming file digests for large text files.

use encoding_rs::DecoderResult;
use tokio::io::{AsyncReadExt, BufReader};

use crate::ast_truncate::MAX_SOURCE_BYTES;
use crate::truncate::{DEFAULT_MAX_LINES, TruncationOptions, TruncationResult};

use super::digest::{FNV_OFFSET_BASIS, FNV_PRIME};
use super::state::DigestMeta;
use super::text::Request;
use super::*;

const CHUNK_BYTES: usize = 64 * 1024;

struct Page {
    from: usize,
    retain_bytes: usize,
    lines: usize,
    decoded_bytes: usize,
    ends_in_newline: bool,
    text: String,
    source: Option<String>,
    line_lengths: Vec<usize>,
}

impl Page {
    fn new(request: &Request<'_>) -> Self {
        Self {
            from: text::start_line(request.offset) as usize,
            retain_bytes: request.output_bytes().saturating_add(4),
            lines: 0,
            decoded_bytes: 0,
            ends_in_newline: false,
            text: String::new(),
            source: crate::ast_truncate::supports_path(request.absolute_path).then(String::new),
            line_lengths: Vec::new(),
        }
    }

    fn push(&mut self, decoded: &str) {
        if decoded.is_empty() {
            return;
        }
        self.decoded_bytes = self.decoded_bytes.saturating_add(decoded.len());
        self.ends_in_newline = decoded.ends_with('\n');
        if let Some(source) = &mut self.source {
            if source.len().saturating_add(decoded.len()) <= MAX_SOURCE_BYTES {
                source.push_str(decoded);
            } else {
                self.source = None;
            }
        }
        for segment in decoded.split_inclusive('\n') {
            let line_index = self.lines;
            if line_index >= self.from && line_index - self.from < DEFAULT_MAX_LINES {
                let slot = line_index - self.from;
                if self.line_lengths.len() <= slot {
                    self.line_lengths.resize(slot + 1, 0);
                }
                self.line_lengths[slot] += segment.len() - usize::from(segment.ends_with('\n'));
            }
            if line_index >= self.from && line_index - self.from <= DEFAULT_MAX_LINES {
                let remaining = self.retain_bytes.saturating_sub(self.text.len());
                let end = segment.floor_char_boundary(remaining.min(segment.len()));
                self.text.push_str(&segment[..end]);
                if end < segment.len() {
                    self.retain_bytes = self.text.len();
                }
            }
            self.lines += usize::from(segment.ends_with('\n'));
        }
    }
}

struct StreamDigest {
    hash: u64,
}

impl StreamDigest {
    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.hash = (self.hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
        }
    }
}

async fn collect(
    file: tokio::fs::File,
    request: &Request<'_>,
) -> Result<(Page, StreamDigest, DetectedEncoding), ToolOperationError> {
    let mut reader = BufReader::new(file);
    let mut prefix = vec![0; CHUNK_BYTES];
    let mut filled = 0;
    let mut eof = false;
    while filled < prefix.len() {
        let count = reader
            .read(&mut prefix[filled..])
            .await
            .map_err(|e| ToolOperationError::from_io("read", request.absolute_path, e))?;
        if count == 0 {
            eof = true;
            break;
        }
        filled += count;
    }
    prefix.truncate(filled);
    let detected = match detect_prefix(&prefix, eof, request.settings.encoding.hint()) {
        Ok(detected) => detected,
        Err(error) => {
            let (code, message) = crate::encoding::detect_error(error);
            return Err(ToolOperationError::with_code(code, message));
        }
    };
    let encoding = detected.encoding;
    let skip = detected.bom.len().min(prefix.len());
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut digest = StreamDigest {
        hash: FNV_OFFSET_BASIS,
    };
    let mut page = Page::new(request);
    let mut input = vec![0; CHUNK_BYTES];
    let mut decoded = String::with_capacity(CHUNK_BYTES * 3 + 16);
    digest.update(&prefix);
    let mut malformed = !decode_chunk(&mut decoder, &prefix[skip..], eof, &mut decoded, &mut page);
    if !eof {
        loop {
            let count = reader
                .read(&mut input)
                .await
                .map_err(|e| ToolOperationError::from_io("read", request.absolute_path, e))?;
            digest.update(&input[..count]);
            if !malformed {
                malformed = !decode_chunk(
                    &mut decoder,
                    &input[..count],
                    count == 0,
                    &mut decoded,
                    &mut page,
                );
            }
            if count == 0 {
                break;
            }
        }
    }
    if malformed {
        let error = crate::encoding::DetectError::InvalidEncoding(encoding);
        let (code, message) = crate::encoding::detect_error(error);
        return Err(ToolOperationError::with_code(code, message));
    }
    Ok((page, digest, detected))
}

fn detect_prefix(
    prefix: &[u8],
    eof: bool,
    hint: Option<&'static Encoding>,
) -> Result<DetectedEncoding, crate::encoding::DetectError> {
    match crate::encoding::detect(prefix, hint) {
        Ok(detected) => Ok(detected),
        Err(error) => {
            // 分块边界可能截断一个多字节序列；去掉尾部最多 3 个字节再试。
            if !eof && prefix.len() > 4 {
                for trim in 1..=3.min(prefix.len() - 1) {
                    if let Ok(detected) =
                        crate::encoding::detect(&prefix[..prefix.len() - trim], hint)
                    {
                        return Ok(detected);
                    }
                }
            }
            Err(error)
        }
    }
}

fn decode_chunk(
    decoder: &mut encoding_rs::Decoder,
    input: &[u8],
    last: bool,
    decoded: &mut String,
    page: &mut Page,
) -> bool {
    decoded.clear();
    let (result, _) = decoder.decode_to_string_without_replacement(input, decoded, last);
    if result != DecoderResult::InputEmpty {
        return false;
    }
    page.push(decoded);
    true
}

pub(super) async fn read_paged(
    request: &Request<'_>,
    file: tokio::fs::File,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    let (page, digest, encoding) = match collect(file, request).await {
        Ok(page) => page,
        Err(error)
            if matches!(
                error.code.as_deref(),
                Some("invalid_encoding" | "invalid_utf8" | "binary" | "encoding_uncertain")
            ) =>
        {
            return Ok(read_failure(error));
        }
        Err(error) => return Err(operation_error(error)),
    };
    let version = request.local_ranges.then_some(digest.hash);
    if let Err(error) = request.verify_preview(version) {
        return Ok(read_failure(error));
    }
    let implicit_last = request.settings.line_numbers && page.ends_in_newline;
    let total = page.lines + usize::from(!implicit_last);
    let selected = request.bounds(total)?;
    let selected_count = selected.len();
    let mut rendered = text::numbered_selection(
        page.text.split('\n').take(selected_count),
        selected.start,
        total,
        implicit_last,
        request.settings.line_numbers && page.decoded_bytes > 0,
    );
    let truncated_input = rendered.split('\n').count() < selected_count
        || page.text.len() >= page.retain_bytes
            && selected_count > page.text.bytes().filter(|&b| b == b'\n').count();
    let max_bytes = request.output_bytes();
    // The footer has to describe total lines and where to continue. Keep its
    // bytes inside the advertised page limit instead of appending after a
    // page that already consumed the whole limit.
    let notice_reserve = 768.min(max_bytes / 4);
    let content_bytes = max_bytes.saturating_sub(notice_reserve);
    let options = TruncationOptions::new().with_max_bytes(content_bytes);
    let mut truncation = truncate_head_with_partial_first_line(&rendered, &options);
    if truncated_input || truncation.truncated {
        if !truncation.last_line_partial
            && let Some(source) = page.source.as_deref()
            && let Some((outline, ranges)) =
                request.structured_preview(source, selected.clone(), &truncation, version, total)
        {
            return Ok(finish(
                request,
                digest,
                encoding,
                total,
                outline.content.clone(),
                Some(outline),
                ranges,
            ));
        }
        if truncated_input {
            truncation.truncated = true;
            truncation.truncated_by.get_or_insert(TruncatedBy::Bytes);
            if !truncation.content.ends_with('\n') && truncation.content == rendered {
                truncation.last_line_partial = true;
            }
        }
    }
    let complete = if truncation.truncated {
        truncation
            .output_lines
            .saturating_sub(u64::from(truncation.last_line_partial))
            .min(selected_count as u64) as usize
    } else {
        selected_count
    };
    let ranges = text::visible_range(selected.start, complete as u64, total, implicit_last);
    if truncation.truncated {
        truncation.total_lines = selected_count as u64;
        rendered = truncation.content.clone();
    }
    let partial_line = truncation
        .last_line_partial
        .then_some(selected.start + truncation.output_lines as usize - 1);
    let shown_end = partial_line.map_or(selected.start + complete, |line| line + 1);
    let next = partial_line.map_or(selected.start + complete + 1, |line| line + 2);
    let limit_note = truncation.truncated.then(|| {
        format!(
            " ({} limit)",
            crate::truncate::format_size(max_bytes as u64)
        )
    });
    let continue_note = if partial_line.is_some() {
        format!("Read another byte slice of line {shown_end} before offset={next}.")
    } else {
        format!("Use offset={next} to continue.")
    };
    let mut notice = format!(
        "\n\n[Showing lines {}-{} of {total}{}. {continue_note}]",
        selected.start + 1,
        shown_end,
        limit_note.unwrap_or_default(),
    );
    if let Some(detail) = partial_line_notice(request, &truncation, partial_line, &page, max_bytes)
    {
        notice.push_str(&detail);
    }
    if (truncation.truncated || partial_line.is_some() || !request.settings.line_numbers)
        && (next <= total || partial_line.is_some())
        && (partial_line.is_some() || rendered.len().saturating_add(notice.len()) <= max_bytes)
    {
        rendered.push_str(&notice);
    }
    if truncation.truncated {
        truncation.max_bytes = max_bytes as u64;
    }
    let details = truncation.truncated.then_some(truncation);
    Ok(finish(
        request, digest, encoding, total, rendered, details, ranges,
    ))
}

fn partial_line_notice(
    request: &Request<'_>,
    truncation: &TruncationResult,
    partial_line: Option<usize>,
    page: &Page,
    max_bytes: usize,
) -> Option<String> {
    let line_index = partial_line?;
    let line_bytes = *page.line_lengths.get(line_index.checked_sub(page.from)?)?;
    let shown = truncation
        .content
        .rsplit('\n')
        .next()
        .map_or(truncation.content.len(), |line| {
            if request.settings.line_numbers {
                line.split_once('\t')
                    .map_or(line.len(), |(_, body)| body.len())
            } else {
                line.len()
            }
        });
    Some(format!(
        "\n[Line {} is {} bytes and was only partially shown; this page showed its first {} bytes. Use bash with sed and byte offsets for another slice: sed -n '{}p' '{}' | tail -c +{} | head -c {max_bytes}]",
        line_index + 1,
        line_bytes,
        shown,
        line_index + 1,
        request.path,
        shown.saturating_add(1),
    ))
}

fn finish(
    request: &Request<'_>,
    digest: StreamDigest,
    encoding: DetectedEncoding,
    total_lines: usize,
    mut output: String,
    details: Option<TruncationResult>,
    ranges: Vec<LineRange>,
) -> AgentToolResult<JsonValue> {
    if let Some(note) = encoding.read_note() {
        output.push_str(&note);
    }
    let record = request.read_state.store_digest_encoded(
        request.absolute_path,
        digest.hash,
        total_lines as u64,
        ranges,
        true,
        DigestMeta {
            selection: request.selection,
            baseline: None,
            encoding: Some(encoding),
            excerpt_safe: false,
        },
    );
    if record.is_some_and(|(_, unchanged)| unchanged) {
        return unchanged_response();
    }
    read_success(
        text::text_blocks(output),
        details.map(|truncation| ReadToolDetails {
            truncation: Some(truncation),
            pdf: None,
        }),
    )
}
