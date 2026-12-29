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
use crate::truncate::TruncationOptions;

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

/// `read` 工具在 PDF 分支之后调用：扩展名是 `.docx/.xlsx/.pptx` 时读字节并解析。
/// 不是这三种扩展名返回 `None`，调用方继续走原有文本/图片分支。
pub(crate) async fn try_read(
    execute: &ReadExecute,
    absolute_path: &Path,
    read_state: &ReadScope,
) -> Option<AgentToolResult<JsonValue>> {
    let format = OfficeFormat::from_path(absolute_path)?;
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
    let text = truncate_office_text(&text, execute.text.max_output_bytes);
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

fn truncate_office_text(text: &str, max_output_bytes: usize) -> String {
    let result = crate::truncate::truncate_head(
        text,
        &TruncationOptions::new().with_max_bytes(max_output_bytes),
    );
    if !result.truncated {
        return result.content;
    }
    format!(
        "{}\n\n[内容已截断：原始 {} 行 / {} 字节，已显示 {} 行 / {} 字节]",
        result.content,
        result.total_lines,
        result.total_bytes,
        result.output_lines,
        result.output_bytes
    )
}

#[cfg(test)]
mod tests;
