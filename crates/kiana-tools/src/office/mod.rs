//! Office 文档（.docx / .xlsx / .pptx）的只读结构化文本解析。
//!
//! 只解析 ZIP 里的 OOXML 部件，不修改文件、不做渲染；每个文本块都带位置标注
//! （`第 N 段`、`Sheet!A1`、`Slide N`），供模型引用。

mod docx;
mod error;
mod pptx;
mod rels;
mod xlsx;
pub mod xlsx_form;
mod xml;

use std::collections::HashMap;
use std::path::Path;

use kiana_agent_core::AgentToolResult;
use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};

use crate::read::{ReadExecute, ReadScope};

use error::OfficeReadError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OfficeFormat {
    Docx,
    Xlsx,
    Pptx,
}

impl OfficeFormat {
    fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        if extension.eq_ignore_ascii_case("docx") {
            Some(Self::Docx)
        } else if extension.eq_ignore_ascii_case("xlsx") {
            Some(Self::Xlsx)
        } else if extension.eq_ignore_ascii_case("pptx") {
            Some(Self::Pptx)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Docx => "Word",
            Self::Xlsx => "Excel",
            Self::Pptx => "PowerPoint",
        }
    }

    fn main_part(self) -> &'static str {
        match self {
            Self::Docx => "word/document.xml",
            Self::Xlsx => "xl/workbook.xml",
            Self::Pptx => "ppt/presentation.xml",
        }
    }

    fn content_type_marker(self) -> &'static str {
        match self {
            Self::Docx => "wordprocessingml",
            Self::Xlsx => "spreadsheetml",
            Self::Pptx => "presentationml",
        }
    }

    fn parse(self, entries: &HashMap<String, Vec<u8>>) -> Result<String, OfficeReadError> {
        match self {
            Self::Docx => docx::parse(entries),
            Self::Xlsx => xlsx::parse(entries),
            Self::Pptx => pptx::parse(entries),
        }
    }
}

pub(crate) fn is_office(path: &Path) -> bool {
    OfficeFormat::from_path(path).is_some()
}

/// `read` 工具在 PDF 分支之后调用：扩展名是 `.docx/.xlsx/.pptx` 时读字节并解析。
/// 不是这三种扩展名返回 `None`，调用方继续走原有文本/图片分支。
pub(crate) async fn try_read(
    execute: &ReadExecute,
    absolute_path: &Path,
    read_state: &ReadScope,
    params: &JsonValue,
) -> Option<AgentToolResult<JsonValue>> {
    let format = OfficeFormat::from_path(absolute_path)?;
    if params.get("previewVersion").is_some() {
        return Some(crate::read::read_failure(
            crate::read::ToolOperationError::with_code(
                "invalid_preview_range",
                "Office 暂不支持 previewVersion。",
            ),
        ));
    }
    let byte_range = params
        .get("byteStart")
        .and_then(JsonValue::as_u64)
        .zip(params.get("byteEnd").and_then(JsonValue::as_u64))
        .and_then(|(start, end)| Some(usize::try_from(start).ok()?..usize::try_from(end).ok()?));
    let buffer = match execute.operations.read_file(absolute_path).await {
        Ok(buffer) => buffer,
        Err(error) => return Some(crate::read::read_failure(error)),
    };
    let limit = execute.text.max_file_bytes;
    if buffer.len() as u64 > limit {
        return Some(crate::read::read_failure(crate::read::file_size_error(
            buffer.len() as u64,
            limit,
        )));
    }
    let text = match parse_office(format, &buffer) {
        Ok(text) => text,
        Err(error) => return Some(crate::read::read_failure(error.into_operation_error())),
    };
    let offset = crate::read::JsOptionalNumber::from_json(params.get("offset"));
    let limit = crate::read::JsOptionalNumber::from_json(params.get("limit"));
    let text = match page_office_text(
        &text,
        execute.text.output_bytes(),
        execute.text.line_numbers,
        offset,
        limit,
        byte_range,
    ) {
        Ok(text) => text,
        Err(message) => {
            return Some(crate::read::read_failure(
                crate::read::ToolOperationError::with_code("invalid_offset", message),
            ));
        }
    };
    read_state.record_read(absolute_path, &buffer, Vec::new(), false);
    let content = vec![UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text,
        text_signature: None,
    })];
    Some(crate::read::read_success(content, None))
}

fn parse_office(format: OfficeFormat, bytes: &[u8]) -> Result<String, OfficeReadError> {
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        return Err(OfficeReadError::LegacyBinaryOrEncrypted);
    }
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(OfficeReadError::NotOffice(format!(
            "{} 文件的文件头不是 ZIP（文件可能已损坏）",
            format.name()
        )));
    }
    let entries =
        kiana_core::zip::read_zip_entries(bytes, &kiana_core::zip::ZipReadLimits::default())?;
    verify_main_part(format, &entries)?;
    format.parse(&entries)
}

fn verify_main_part(
    format: OfficeFormat,
    entries: &HashMap<String, Vec<u8>>,
) -> Result<(), OfficeReadError> {
    if !entries.contains_key(format.main_part()) {
        return Err(OfficeReadError::MissingPart(format!(
            "{} 文档缺少 {}",
            format.name(),
            format.main_part()
        )));
    }
    if let Some(content_type) = rels::content_type_for(entries, format.main_part()) {
        if !content_type.contains(format.content_type_marker()) {
            return Err(OfficeReadError::MissingPart(format!(
                "{} 的 Content-Type 不是 {}",
                format.main_part(),
                format.name()
            )));
        }
    }
    Ok(())
}

// Offset is always a 1-based line in the parsed document, including headings.
fn page_office_text(
    text: &str,
    max_bytes: usize,
    line_numbers: bool,
    offset: crate::read::JsOptionalNumber,
    limit: crate::read::JsOptionalNumber,
    byte_range: Option<std::ops::Range<usize>>,
) -> Result<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = if offset.is_defined() {
        (offset.as_number() - 1.0).max(0.0) as usize
    } else {
        0
    };
    if start >= lines.len() && (start > 0 || !lines.is_empty()) {
        return Err(format!(
            "Offset {} is beyond end of file ({} lines total)",
            offset.as_number(),
            lines.len()
        ));
    }
    if let Some(range) = byte_range {
        let line = lines
            .get(start)
            .ok_or_else(|| "字节范围没有对应行".to_string())?;
        if range.start >= range.end
            || range.end != line.len()
            || !line.is_char_boundary(range.start)
        {
            return Err(
                "Office 字节范围必须从 UTF-8 字符边界开始，byteEnd 为该行字节长度。".to_string(),
            );
        }
        return office_line_fragment(
            line,
            start,
            range.start,
            lines.len(),
            max_bytes,
            line_numbers,
        );
    }
    let requested = if limit.is_defined() {
        limit.as_number().max(0.0) as usize
    } else {
        usize::MAX
    };
    let end = start
        .saturating_add(requested.min(crate::truncate::DEFAULT_MAX_LINES))
        .min(lines.len());
    let mut content = String::new();
    let mut next = start;
    for line in &lines[start..end] {
        let rendered = if line_numbers {
            format!("{}\t{line}", next + 1)
        } else {
            (*line).to_string()
        };
        let separator = usize::from(next > start);
        // Leave room for the continuation note if more lines remain.
        let note = if next + 1 < lines.len() {
            format!("\n\n[内容已截断：继续读取请使用 offset={}]", next + 2)
        } else {
            String::new()
        };
        if content.len() + separator + rendered.len() + note.len() > max_bytes {
            break;
        }
        if separator != 0 {
            content.push('\n');
        }
        content.push_str(&rendered);
        next += 1;
    }
    if next < lines.len() {
        if next == start {
            return Err(if requested == 0 {
                "limit 必须大于 0 才能继续读取".to_string()
            } else {
                return office_line_fragment(
                    lines[start],
                    start,
                    0,
                    lines.len(),
                    max_bytes,
                    line_numbers,
                );
            });
        }
        content.push_str(&format!(
            "\n\n[内容已截断：继续读取请使用 offset={}]",
            next + 1
        ));
    }
    Ok(content)
}

fn office_line_fragment(
    line: &str,
    index: usize,
    from: usize,
    total: usize,
    max_bytes: usize,
    line_numbers: bool,
) -> Result<String, String> {
    let prefix = if line_numbers {
        format!("{}\t", index + 1)
    } else {
        String::new()
    };
    let mut end = line.len().min(from.saturating_add(max_bytes));
    while end > from {
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        if end == from {
            break;
        }
        let note = if end < line.len() {
            format!(
                "\n\n[继续：offset={}, limit=1, byteStart={}, byteEnd={}]",
                index + 1,
                end,
                line.len()
            )
        } else if index + 1 < total {
            format!("\n\n[继续：offset={}]", index + 2)
        } else {
            String::new()
        };
        if prefix.len() + end - from + note.len() <= max_bytes {
            return Ok(format!("{prefix}{}{note}", &line[from..end]));
        }
        end -= 1;
    }
    Err("输出上限太小，无法返回一个字符和续读提示。".to_string())
}

#[cfg(test)]
mod tests;
