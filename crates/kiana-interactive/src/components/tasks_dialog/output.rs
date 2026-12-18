//! Bounded, sanitized reads of a background task's output file.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use kiana_core::ansi::strip_ansi;
use kiana_tui::text::{truncate_to_width, visible_width};

/// 输出尾部视图一次读取的最大字节数（32 KiB）。只 seek 到尾部读这一段，不整文件读入。
pub const TASK_OUTPUT_MAX_BYTES: u64 = 32 * 1024;

/// 输出尾部视图最多保留的行数（最后 200 行）。
pub const TASK_OUTPUT_MAX_LINES: usize = 200;

/// 输出单行在显示前的最大可见宽度。超长行先截断，避免每帧对长字符串重复计算宽度。
pub const TASK_OUTPUT_LINE_MAX_WIDTH: usize = 240;

/// 输出文件尾部的一次读取结果（已清洗、已按行/字节预算截断）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutputTail {
    /// 显示行；最多 [`TASK_OUTPUT_MAX_LINES`] 行，超长行已截断到
    pub lines: Vec<String>,
    /// 是否丢弃了开头内容（文件超过字节预算，或行数超过行预算）。
    pub truncated: bool,
    /// 读取时文件末尾的字节偏移（即文件大小）。
    pub file_bytes: u64,
}

/// 输出读取回调的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutputSource {
    /// 输出文件不存在：任务可能刚启动、尚未创建输出文件，或文件已被清理。
    Missing,
    /// 读取成功的尾部内容；空文件是 `lines` 为空且 `truncated = false`。
    Loaded(TaskOutputTail),
}

/// 读取输出文件的尾部并转换成可直接渲染的行。
pub fn read_output_tail(path: impl AsRef<Path>) -> io::Result<TaskOutputSource> {
    let mut file = match open_output_file(path.as_ref()) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(TaskOutputSource::Missing);
        }
        Err(error) => return Err(error),
    };

    let (bytes, file_bytes) = read_tail_bytes(&mut file, TASK_OUTPUT_MAX_BYTES)?;
    let mut truncated = file_bytes > TASK_OUTPUT_MAX_BYTES;

    let text = String::from_utf8_lossy(&bytes);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let normalized = normalized.strip_suffix('\n').unwrap_or(normalized.as_str());
    let mut raw_lines: Vec<&str> = if normalized.is_empty() {
        Vec::new()
    } else {
        normalized.split('\n').collect()
    };
    if raw_lines.len() > TASK_OUTPUT_MAX_LINES {
        raw_lines.drain(..raw_lines.len() - TASK_OUTPUT_MAX_LINES);
        truncated = true;
    }

    let lines = raw_lines
        .iter()
        .map(|line| truncate_output_line(&sanitize_output_line(line), TASK_OUTPUT_LINE_MAX_WIDTH))
        .collect();
    Ok(TaskOutputSource::Loaded(TaskOutputTail {
        lines,
        truncated,
        file_bytes,
    }))
}

/// 从可 seek 的 reader 读取最后 `max_bytes` 字节。
pub fn read_tail_bytes<R: Read + Seek>(
    reader: &mut R,
    max_bytes: u64,
) -> io::Result<(Vec<u8>, u64)> {
    let end = reader.seek(SeekFrom::End(0))?;
    let start = end.saturating_sub(max_bytes);
    reader.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    reader.by_ref().take(max_bytes).read_to_end(&mut bytes)?;
    Ok((bytes, end))
}

/// 以只读方式打开输出文件；Unix 上不跟随符号链接（与写入路径的 `O_NOFOLLOW` 一致）。
fn open_output_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// 清洗一行输出，供终端安全渲染。
pub fn sanitize_output_line(line: &str) -> String {
    let without_ansi = strip_ansi(line);
    let mut output = String::with_capacity(without_ansi.len());
    for character in without_ansi.chars() {
        match character {
            '\t' => output.push_str("    "),
            '\r' => {}
            other if other.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(output, "\\x{:02x}", other as u32);
            }
            other => output.push(other),
        }
    }
    output
}

/// 把清洗后的输出行截断到 `max_width` 可见列；超宽时以 `…` 结尾。
pub fn truncate_output_line(line: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if visible_width(line) <= max_width {
        return line.to_string();
    }
    // 本仓库的 `truncate_to_width` 会在省略号前后插入 SGR reset（JS 实现的历史行为）；
    // 输入行已由 [`sanitize_output_line`] 清洗成纯文本，这里再剥一次，保证结果只含可见字符。
    strip_ansi(&truncate_to_width(line, max_width, "…", false))
}

// 格式化与清洗助手

/// 去掉终端不安全字符并把文本折叠成单行。
pub(super) fn sanitize_task_text(text: &str) -> String {
    let mut without_escapes = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            // 跳过一整条转义序列；未知形式只丢掉 ESC 与其后的一个字符。
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') | Some('_') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        match character {
            '\r' | '\n' | '\t' => without_escapes.push(' '),
            other if other.is_control() => {}
            other => without_escapes.push(other),
        }
    }

    let mut collapsed = String::with_capacity(without_escapes.len());
    let mut last_was_space = false;
    for character in without_escapes.chars() {
        if character == ' ' {
            if last_was_space {
                continue;
            }
            last_was_space = true;
        } else {
            last_was_space = false;
        }
        collapsed.push(character);
    }
    collapsed.trim().to_string()
}
