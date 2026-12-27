//! 命令行消息里句子中间的 `@路径` 引用。
//!
//! `@file` 位置参数走 [`crate::cli::file_processor`]；本模块补上写在句子里的
//! `@path` / `@"带空格 path"`：文件存在就按同样的 `<file name="…">` 格式附上内容
//! （小文件全文，大文件只附开头和总行数），图片作为图片附件；找不到就保持原文，
//! 只返回待提醒的 token。

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use kiana_ai::types::{ImageContent, ImageKind};
use kiana_core::image_process::{ProcessImageOptions, ProcessImageResult, process_image};
use kiana_core::mime::detect_supported_image_mime_type;
use kiana_core::text::strip_bom;
use kiana_tools::path_utils::resolve_read_path;

/// 大文件只附开头这么多字节。
const MAX_BYTES: u64 = 256 * 1024;
/// 大文件只附开头这么多行。
const MAX_LINES: usize = 2000;
/// 图片附件大小上限（与 `/attach` 一致）。
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// 判断图片类型时只读开头这么多字节（与 mime 模块一致）。
const SNIFF_BYTES: u64 = 4100;

/// [`expand`] 的结果。
#[derive(Debug, Default)]
pub struct InlineReferences {
    /// 要并进初始消息的 `<file>` 内容块。
    pub text: String,
    /// 图片附件。
    pub images: Vec<ImageContent>,
    /// 没找到的 `@token`：消息原文不变，只提醒。
    pub missing: Vec<String>,
    /// 找到了但没附上的 `@token（原因）`。
    pub skipped: Vec<String>,
}

/// 扫描所有消息里句子中间的 `@path`，把找到的文件内容与图片取出来。
pub fn expand(messages: &[String]) -> InlineReferences {
    expand_in(messages, &std::env::current_dir().unwrap_or_default())
}

fn expand_in(messages: &[String], cwd: &Path) -> InlineReferences {
    let cwd = cwd.to_string_lossy().into_owned();
    let mut result = InlineReferences::default();
    let mut seen = HashSet::new();
    for message in messages {
        for token in mentions(message) {
            if !seen.insert(token.clone()) {
                continue;
            }
            match attach(&resolve_read_path(&token, &cwd), &mut result) {
                Ok(()) => {}
                Err(AttachError::Missing) => result.missing.push(format!("@{token}")),
                Err(AttachError::Skipped(reason)) => {
                    result.skipped.push(format!("@{token}（{reason}）"));
                }
            }
        }
    }
    result
}

enum AttachError {
    Missing,
    Skipped(&'static str),
}

fn mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = text[cursor..].find('@') {
        let at = cursor + offset;
        cursor = at + 1;
        if at > 0
            && !text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace)
        {
            continue;
        }
        let rest = &text[at + 1..];
        if let Some(quoted) = rest.strip_prefix('"') {
            let Some(close) = quoted.find('"') else {
                continue;
            };
            if close > 0 {
                out.push(quoted[..close].to_owned());
                cursor = at + 2 + close + 1;
            }
            continue;
        }
        let end = rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace() || "。，,！？?!".contains(*c))
            .map_or(rest.len(), |(j, _)| j);
        if end > 0 {
            out.push(rest[..end].to_owned());
        }
        cursor = at + 1 + end;
    }
    out
}

/// 附上一个路径。`Missing` 表示要提醒用户没找到；`Skipped` 带上没附上的原因。
fn attach(absolute: &Path, result: &mut InlineReferences) -> Result<(), AttachError> {
    let metadata = match std::fs::metadata(absolute) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(AttachError::Missing);
        }
        Err(_) => return Err(AttachError::Skipped("无法读取")),
    };
    if !metadata.is_file() {
        return Err(AttachError::Skipped("不是普通文件"));
    }
    if metadata.len() == 0 {
        return Ok(());
    }
    let mut file = match std::fs::File::open(absolute) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(AttachError::Missing);
        }
        Err(_) => return Err(AttachError::Skipped("无法读取")),
    };
    let metadata = file
        .metadata()
        .map_err(|_| AttachError::Skipped("无法读取"))?;
    let mut probe = Vec::new();
    if file
        .by_ref()
        .take(SNIFF_BYTES)
        .read_to_end(&mut probe)
        .is_err()
    {
        return Err(AttachError::Skipped("读取失败"));
    }
    if let Some(mime) = detect_supported_image_mime_type(&probe) {
        return attach_image(file, probe, metadata.len(), &mime, absolute, result);
    }
    attach_text(file, probe, metadata.len(), absolute, result)
}

fn attach_image(
    mut file: std::fs::File,
    mut bytes: Vec<u8>,
    total_bytes: u64,
    mime: &str,
    absolute: &Path,
    result: &mut InlineReferences,
) -> Result<(), AttachError> {
    let name = absolute.to_string_lossy();
    if name.contains('"') {
        return Err(AttachError::Skipped("路径含引号"));
    }
    if total_bytes > MAX_IMAGE_BYTES {
        return Err(AttachError::Skipped("图片超过 32 MiB"));
    }
    let budget = MAX_IMAGE_BYTES + 1 - bytes.len() as u64;
    if file.by_ref().take(budget).read_to_end(&mut bytes).is_err() {
        return Err(AttachError::Skipped("读取失败"));
    }
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(AttachError::Skipped("图片超过 32 MiB"));
    }
    let options = ProcessImageOptions {
        auto_resize_images: Some(false),
        resize_options: None,
    };
    match process_image(&bytes, mime, Some(options)) {
        ProcessImageResult::Err { message } => {
            // 与独立 `@file` 一致：失败只影响文本，文案原样放进标签，不产生附件。
            result
                .text
                .push_str(&format!("<file name=\"{name}\">{message}</file>\n"));
            Ok(())
        }
        ProcessImageResult::Ok {
            data,
            mime_type,
            hints,
        } => {
            result.images.push(ImageContent {
                kind_image: ImageKind::Image,
                data,
                mime_type,
            });
            // 与独立 `@file` 一致：文本里只保留 hints（格式转换提示）；没有 hints 时是空标签。
            if hints.is_empty() {
                result
                    .text
                    .push_str(&format!("<file name=\"{name}\"></file>\n"));
            } else {
                result.text.push_str(&format!(
                    "<file name=\"{name}\">{}</file>\n",
                    hints.join("\n")
                ));
            }
            Ok(())
        }
    }
}

fn attach_text(
    mut file: std::fs::File,
    mut bytes: Vec<u8>,
    total_bytes: u64,
    absolute: &Path,
    result: &mut InlineReferences,
) -> Result<(), AttachError> {
    let budget = MAX_BYTES + 1 - bytes.len() as u64;
    if file.by_ref().take(budget).read_to_end(&mut bytes).is_err() {
        return Err(AttachError::Skipped("读取失败"));
    }
    let clipped = bytes.len() as u64 > MAX_BYTES;
    if bytes.contains(&0) {
        return Err(AttachError::Skipped("不是文本文件"));
    }
    let mut cut_mid_line = false;
    if clipped {
        let stop = bytes[..MAX_BYTES as usize]
            .iter()
            .rposition(|b| *b == b'\n');
        cut_mid_line = stop.is_none() && bytes.get(MAX_BYTES as usize) != Some(&b'\n');
        bytes.truncate(stop.map_or(MAX_BYTES as usize, |i| i + 1));
    }
    let text = strip_bom(&String::from_utf8_lossy(&bytes));
    let mut lines = text.lines();
    let head: Vec<&str> = lines.by_ref().take(MAX_LINES).collect();
    let has_more = lines.next().is_some();
    let name = absolute.to_string_lossy();
    if name.contains('"') {
        return Err(AttachError::Skipped("路径含引号"));
    }
    if !clipped && !has_more {
        result.text.push_str(&format!(
            "<file name=\"{name}\" content-bytes=\"{}\">\n{text}\n</file>\n",
            text.len()
        ));
        return Ok(());
    }
    let Ok((_, total_lines)) = kiana_tools::read::fingerprint_file_digest(absolute) else {
        return Err(AttachError::Skipped("读取失败"));
    };
    let shown = head.len();
    let head = head.join("\n");
    if cut_mid_line {
        result.text.push_str(&format!(
            "<file name=\"{name}\" total-lines=\"{total_lines}\" total-bytes=\"{total_bytes}\" content-bytes=\"{}\">\n{head}\n</file>\n\n文件共 {total_lines} 行，这里只附了第 1 行的前 {} 字节，用 read 工具按行继续读。\n",
            head.len(),
            head.len()
        ));
        return Ok(());
    }
    result.text.push_str(&format!(
        "<file name=\"{name}\" total-lines=\"{total_lines}\" total-bytes=\"{total_bytes}\" content-bytes=\"{}\">\n{head}\n</file>\n\n文件共 {total_lines} 行，这里只附前 {shown} 行，用 read 工具按行继续读。\n",
        head.len()
    ));
    Ok(())
}

#[cfg(test)]
mod tests;
