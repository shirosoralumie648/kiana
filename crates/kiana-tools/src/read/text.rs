//! In-memory formatting for bounded text reads.

use std::ops::Range;

use crate::truncate::{
    DEFAULT_MAX_LINES, TruncationOptions, TruncationResult, format_size, truncate_head,
};

use super::*;

impl ReadTextSettings {
    pub(super) fn description(self) -> String {
        let max_output_bytes = self.output_bytes();
        let mut description = if max_output_bytes == DEFAULT_MAX_BYTES {
            format!(
                "Read the contents of a file. Supports text files and images (jpg, png, gif, webp, bmp). Images are sent as attachments. Word (.docx), Excel (.xlsx) and PowerPoint (.pptx) files are read as structured text with position markers. For text files, output is truncated to {DEFAULT_MAX_LINES} lines or {}KB (whichever is hit first). Use offset/limit for large files. When you need the full file, continue with offset until complete.",
                DEFAULT_MAX_BYTES / 1024
            )
        } else {
            format!(
                "Read the contents of a file. Images are sent as attachments. Word (.docx), Excel (.xlsx) and PowerPoint (.pptx) files are read as structured text with position markers. Text output is limited to {DEFAULT_MAX_LINES} lines or {max_output_bytes} bytes. Use offset and limit for large files."
            )
        };
        if self.line_numbers {
            description.push_str(" Line numbers are metadata. Each text line starts with a row number and a TAB. Read the content after the first TAB.");
        }
        description
    }
}

impl ReadExecute {
    pub(super) fn render_buffered_text(
        &self,
        request: &Request<'_>,
        buffer: &[u8],
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let &Request {
            absolute_path,
            settings,
            selection,
            read_state,
            ..
        } = request;
        let version = request.preview_version.map(|_| fingerprint_bytes(buffer));
        if request.byte_range.is_none()
            && let Err(error) = request.verify_preview(version)
        {
            return Ok(read_failure(error));
        }
        let line_numbers = settings.line_numbers;
        let source_path = crate::ast_truncate::supports_path(absolute_path);
        let max_output_bytes = if source_path {
            request.output_bytes()
        } else {
            settings.max_output_bytes
        };
        let (text_content, encoding) = match settings.encoding.decode(buffer) {
            Ok(decoded) => decoded,
            Err(error) => return Ok(read_failure(error)),
        };
        if let Some(byte_range) = request.byte_range.as_ref() {
            return super::fragment::render_fragment(request, &text_content, encoding, byte_range);
        }
        let mut all_lines: Vec<&str> = text_content.split('\n').collect();
        let has_implicit_last_line = line_numbers && text_content.ends_with('\n');
        if has_implicit_last_line {
            all_lines.pop();
        }
        let total_file_lines = all_lines.len();

        // `offset ? Math.max(0, offset - 1) : 0`：0/null/NaN 走 0 分支；负数先减 1
        // 再被 max(0) 折回 0；小数 offset 保留小数，显示值与 slice 都按 JS 语义处理。
        let selected = request.bounds(total_file_lines)?;
        let (selected_start, selected_end) = (selected.start, selected.end);
        let selected_content = numbered_selection(
            all_lines[selected_start..selected_end].iter().copied(),
            selected_start,
            total_file_lines,
            has_implicit_last_line,
            line_numbers && !text_content.is_empty(),
        );

        let options = TruncationOptions::new().with_max_bytes(max_output_bytes);
        let legacy_output = !line_numbers && max_output_bytes == DEFAULT_MAX_BYTES;
        let truncation = if legacy_output {
            truncate_head(&selected_content, &options)
        } else {
            truncate_head_with_partial_first_line(&selected_content, &options)
        };
        if (truncation.truncated || selected_content.len() > request.output_bytes())
            && !truncation.last_line_partial
            && let Some(result) = self.structured_preview_result(
                request,
                buffer,
                &text_content,
                selected_start..selected_end,
                &truncation,
                version,
                total_file_lines,
                encoding,
            )
        {
            return Ok(result);
        }

        let estimated_tokens = selected_content.len().div_ceil(4);
        let max_output_tokens = settings.output_token_limit();
        if !source_path && estimated_tokens > max_output_tokens {
            return Ok(read_failure(ToolOperationError::with_code(
                "token_limit_exceeded",
                format!(
                    "File selection (estimated {estimated_tokens} tokens) exceeds maximum of {max_output_tokens} tokens. Use offset and limit to read a smaller range."
                ),
            )));
        }

        // 部分显示的行不能作为整行编辑的依据。
        let shown_lines = if truncation.truncated {
            truncation.output_lines as usize - usize::from(truncation.last_line_partial)
        } else {
            selected_end.saturating_sub(selected_start)
        };
        let seen_ranges = visible_range(
            selected_start,
            shown_lines as u64,
            total_file_lines,
            has_implicit_last_line,
        );
        let (mut output_text, details) =
            format_buffered_output(request, &all_lines, legacy_output, truncation)?;
        if let Some(note) = encoding.read_note() {
            output_text.push_str(&note);
        }

        let content = text_blocks(output_text);
        // 记录读到的原始字节与可见行范围；write/edit 的写入门禁以此为准。
        // 按解码后的文本计行并保存编码，非 UTF-8 文件也按原编码写回。
        let record = read_state.store_detected(
            absolute_path,
            buffer,
            seen_ranges,
            true,
            selection,
            Some(encoding),
        );
        if record.is_some_and(|(_, unchanged)| unchanged) {
            return Ok(unchanged_response());
        }
        Ok(read_success(content, details))
    }

    #[allow(clippy::too_many_arguments)]
    fn structured_preview_result(
        &self,
        request: &Request<'_>,
        buffer: &[u8],
        text_content: &str,
        selected: Range<usize>,
        truncation: &TruncationResult,
        version: Option<u64>,
        total_file_lines: usize,
        encoding: crate::encoding::DetectedEncoding,
    ) -> Option<AgentToolResult<JsonValue>> {
        let Request {
            absolute_path,
            read_state,
            selection,
            ..
        } = *request;
        let (outline, ranges) = request.structured_preview(
            text_content,
            selected,
            truncation,
            version.or_else(|| request.local_ranges.then(|| fingerprint_bytes(buffer))),
            total_file_lines,
        )?;
        let record = read_state.store_detected(
            absolute_path,
            buffer,
            ranges,
            true,
            selection,
            Some(encoding),
        );
        Some(if record.is_some_and(|(_, unchanged)| unchanged) {
            unchanged_response()
        } else {
            let mut output = outline.content.clone();
            if let Some(note) = encoding.read_note() {
                output.push_str(&note);
            }
            let content = text_blocks(output);
            read_success(
                content,
                Some(ReadToolDetails {
                    truncation: Some(outline),
                    pdf: None,
                }),
            )
        })
    }
}

fn format_buffered_output(
    request: &Request<'_>,
    all_lines: &[&str],
    legacy_output: bool,
    truncation: TruncationResult,
) -> Result<(String, Option<ReadToolDetails>), AgentToolError> {
    let Request {
        path,
        settings,
        offset,
        limit,
        ..
    } = *request;
    let total_file_lines = all_lines.len();
    let start_line = start_line(offset);
    let start_line_display = start_line + 1.0;
    let line_numbers = settings.line_numbers;
    let user_limited_lines = limit
        .is_defined()
        .then(|| js_math_min(start_line + limit.as_number(), total_file_lines as f64) - start_line);
    let mut details = None;
    let mut output_text: String;
    if !legacy_output && truncation.truncated_by == Some(TruncatedBy::Bytes) {
        output_text = byte_truncated_output(
            &truncation,
            start_line_display,
            total_file_lines,
            all_lines,
            path,
            line_numbers,
        );
        details = Some(ReadToolDetails {
            truncation: Some(truncation),
            pdf: None,
        });
    } else if truncation.first_line_exceeds_limit {
        // TS: `Buffer.byteLength(allLines[startLine], "utf-8")`。小数索引不是数组
        // 元素（`allLines[2.5] === undefined`），`Buffer.byteLength(undefined)`
        // 抛 TypeError，整个调用 reject。
        let Some(first_line) = js_array_get(all_lines, start_line) else {
            return Err(AgentToolError {
                        message: "The \"string\" argument must be of type string or an instance of Buffer or ArrayBuffer. Received undefined".to_string(),
                        name: Some("TypeError".to_string()),
                        stack: None,
                    });
        };
        // first_line_size 是 UTF-8 字节数（等价 Buffer.byteLength）；脚注里的
        // path 是用户传入的原文，不是解析后的绝对路径。
        let first_line_size = format_size(first_line.len() as u64);
        let max_bytes_display = format_size(DEFAULT_MAX_BYTES as u64);
        output_text = format!(
            "[Line {} is {first_line_size}, exceeds {max_bytes_display} limit. Use bash: sed -n '{}p' {path} | head -c {DEFAULT_MAX_BYTES}]",
            js_number_text(start_line_display),
            js_number_text(start_line_display),
        );
        details = Some(ReadToolDetails {
            truncation: Some(truncation),
            pdf: None,
        });
    } else if truncation.truncated {
        // 按行或按字节触顶：按字节时脚注额外标注 50.0KB 上限，其余文案逐字对齐 TS。
        let end_line_display = start_line_display + truncation.output_lines as f64 - 1.0;
        let next_offset = end_line_display + 1.0;
        output_text = truncation.content.clone();
        match truncation.truncated_by {
            Some(TruncatedBy::Lines) => {
                output_text.push_str(&format!(
                    "\n\n[Showing lines {}-{} of {total_file_lines}. Use offset={} to continue.]",
                    js_number_text(start_line_display),
                    js_number_text(end_line_display),
                    js_number_text(next_offset),
                ));
            }
            _ => {
                let max_bytes_display = format_size(truncation.max_bytes);
                output_text.push_str(&format!(
                            "\n\n[Showing lines {}-{} of {total_file_lines} ({max_bytes_display} limit). Use offset={} to continue.]",
                            js_number_text(start_line_display),
                            js_number_text(end_line_display),
                            js_number_text(next_offset),
                        ));
            }
        }
        details = Some(ReadToolDetails {
            truncation: Some(truncation),
            pdf: None,
        });
    } else if !line_numbers
        && let Some(user_limited_lines) = user_limited_lines
        && start_line + user_limited_lines < total_file_lines as f64
    {
        // 没有截断但用户 limit 没覆盖到文件末尾：脚注给出剩余行数与下一 offset。
        // 条件与数值都用 JS 算术，负数/小数 limit 的结果见 golden 的
        // limit-negative / offset-fraction 用例。
        let remaining = total_file_lines as f64 - (start_line + user_limited_lines);
        let next_offset = start_line + user_limited_lines + 1.0;
        output_text = format!(
            "{}\n\n[{} more lines in file. Use offset={} to continue.]",
            truncation.content,
            js_number_text(remaining),
            js_number_text(next_offset),
        );
    } else {
        output_text = truncation.content;
    }

    Ok((output_text, details))
}

fn byte_truncated_output(
    truncation: &TruncationResult,
    start_line_display: f64,
    total_file_lines: usize,
    all_lines: &[&str],
    path: &str,
    line_numbers: bool,
) -> String {
    let end_line_display = start_line_display + truncation.output_lines as f64 - 1.0;
    let next_offset = end_line_display + 1.0;
    let max_bytes_display = format_size(truncation.max_bytes);
    let shown_on_line =
        truncation
            .content
            .rsplit('\n')
            .next()
            .map_or(truncation.content.len(), |line| {
                if line_numbers {
                    line.split_once('\t')
                        .map_or(line.len(), |(_, body)| body.len())
                } else {
                    line.len()
                }
            });
    let continue_note = if truncation.last_line_partial {
        format!(
            "Read another byte slice of line {} before offset={}.",
            js_number_text(end_line_display),
            js_number_text(next_offset),
        )
    } else {
        format!("Use offset={} to continue.", js_number_text(next_offset))
    };
    let mut output = truncation.content.clone();
    if !output.is_empty() {
        output.push_str("\n\n");
    }
    output.push_str(&format!(
        "[Showing lines {}-{} of {total_file_lines} ({max_bytes_display} limit). {continue_note}]",
        js_number_text(start_line_display),
        js_number_text(end_line_display),
    ));
    if truncation.last_line_partial {
        let partial_line = start_line_display + truncation.output_lines as f64 - 1.0;
        let line_index = (partial_line - 1.0).max(0.0) as usize;
        if let Some(line) = all_lines.get(line_index) {
            output.push_str(&format!(
                "\n[Line {} is {}. This page showed its first {} bytes; use bash with sed and byte offsets to read another slice: sed -n '{}p' '{}' | tail -c +{} | head -c {}]",
                js_number_text(partial_line),
                format_size(line.len() as u64),
                shown_on_line,
                js_number_text(partial_line),
                path,
                shown_on_line.saturating_add(1),
                truncation.max_bytes,
            ));
        }
    }
    output
}

impl ReadTextSettings {
    pub(crate) fn output_bytes(self) -> usize {
        self.max_output_bytes
            .min(self.output_token_limit().saturating_mul(4))
    }
}

pub(super) struct Request<'a> {
    pub(super) path: &'a str,
    pub(super) absolute_path: &'a Path,
    pub(super) settings: ReadTextSettings,
    pub(super) offset: JsOptionalNumber,
    pub(super) limit: JsOptionalNumber,
    pub(super) selection: Option<ReadSelection>,
    pub(super) preview_version: Option<u64>,
    pub(super) byte_range: Option<Range<usize>>,
    pub(super) local_ranges: bool,
    pub(super) read_state: &'a ReadScope,
}

impl Request<'_> {
    pub(super) fn bounds(&self, total: usize) -> Result<Range<usize>, AgentToolError> {
        let start = start_line(self.offset);
        if start >= total as f64 {
            let offset = js_number_text(self.offset.as_number());
            return Err(AgentToolError {
                message: format!("Offset {offset} is beyond end of file ({total} lines total)"),
                name: None,
                stack: None,
            });
        }
        let limit = self
            .limit
            .is_defined()
            .then(|| js_math_min(start + self.limit.as_number(), total as f64));
        let (start, end) = js_slice_bounds(total, start, limit);
        Ok(start..end.max(start))
    }

    pub(super) fn output_bytes(&self) -> usize {
        self.settings.output_bytes()
    }

    pub(super) fn verify_preview(&self, version: Option<u64>) -> Result<(), ToolOperationError> {
        if self.preview_version.is_some() && self.preview_version != version {
            return Err(ToolOperationError::with_code(
                "stale_preview",
                "File changed after the preview. Read it again without previewVersion to locate current ranges.",
            ));
        }
        Ok(())
    }

    pub(super) fn structured_preview(
        &self,
        source: &str,
        selected: Range<usize>,
        stats: &TruncationResult,
        version: Option<u64>,
        total_file_lines: usize,
    ) -> Option<(TruncationResult, Vec<LineRange>)> {
        let explicit_range = self.offset.is_defined() || self.limit.is_defined();
        let target = if explicit_range { selected } else { 0..0 };
        let max_bytes = self.output_bytes();
        let with_hints = version.is_some();
        let footer = format!(
            "[Source outline of {total_file_lines} lines. Use offset=1 and limit={DEFAULT_MAX_LINES} to read a continuous page.]"
        );
        let footer_bytes = footer.len() + 2;
        let reserve = if with_hints {
            (max_bytes / 3).min(280)
        } else {
            0
        }
        .saturating_add(footer_bytes);
        let mut outline = crate::ast_truncate::truncate_source(
            self.absolute_path,
            source,
            target,
            DEFAULT_MAX_LINES.saturating_sub(3),
            max_bytes.saturating_sub(reserve),
            self.settings.line_numbers,
        )?;
        let hint_limit = max_bytes.saturating_sub(footer_bytes);
        if let Some(version) = version.filter(|_| with_hints && !outline.folded.is_empty()) {
            let header = format!(
                "\n[Folded source ranges for the same path; previewVersion={version:016x}]"
            );
            let mut hints = String::new();
            for row in &outline.folded {
                let offset = row.lines.start + 1;
                let limit = row.lines.len();
                let hint = format!(
                    "\n{}: lines {offset}-{}, offset={offset}, limit={limit}",
                    row.context, row.lines.end
                );
                if outline.content.len() + header.len() + hints.len() + hint.len() <= hint_limit
                    && outline.content.lines().count()
                        + hints.lines().count()
                        + hint.lines().count()
                        + 2
                        <= DEFAULT_MAX_LINES
                {
                    hints.push_str(&hint);
                }
            }
            if !hints.is_empty() {
                outline.content.push_str(&header);
                outline.content.push_str(&hints);
            }
        }
        outline.content.push_str("\n\n");
        outline.content.push_str(&footer);
        let ranges = outline
            .complete_lines
            .into_iter()
            .map(|range| LineRange::new(range.start as u64 + 1, range.end as u64))
            .collect();
        let output_lines = outline.content.lines().count() as u64;
        let output_bytes = outline.content.len() as u64;
        Some((
            TruncationResult {
                content: outline.content,
                truncated: true,
                truncated_by: Some(stats.truncated_by.unwrap_or(TruncatedBy::Bytes)),
                total_lines: total_file_lines as u64,
                output_bytes,
                output_lines,
                last_line_partial: false,
                first_line_exceeds_limit: false,
                max_bytes: max_bytes as u64,
                ..stats.clone()
            },
            ranges,
        ))
    }
}

pub(super) fn start_line(offset: JsOptionalNumber) -> f64 {
    if offset.is_defined() && js_truthy(offset.as_number()) {
        (offset.as_number() - 1.0).max(0.0)
    } else {
        0.0
    }
}

pub(super) fn numbered_selection<'a>(
    lines: impl Iterator<Item = &'a str>,
    from: usize,
    total: usize,
    implicit_last: bool,
    number_lines: bool,
) -> String {
    let mut output = String::new();
    for (index, line) in lines.enumerate() {
        if index > 0 {
            output.push('\n');
        }
        if number_lines {
            let number = from + index + 1;
            let line = if number < total || implicit_last {
                line.strip_suffix('\r').unwrap_or(line)
            } else {
                line
            };
            write!(output, "{number}\t{line}").expect("writing to String cannot fail");
        } else {
            output.push_str(line);
        }
    }
    output
}

pub(super) fn visible_range(
    from: usize,
    complete: u64,
    total: usize,
    implicit_last: bool,
) -> Vec<LineRange> {
    if complete == 0 {
        return Vec::new();
    }
    let end = from.saturating_add(complete as usize).min(total);
    let end = end + usize::from(implicit_last && end == total);
    vec![LineRange::new(from as u64 + 1, end as u64)]
}

pub(super) fn text_blocks(text: String) -> Vec<UserContentBlock> {
    vec![UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text,
        text_signature: None,
    })]
}
