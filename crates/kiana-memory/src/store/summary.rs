use std::fs;

use crate::error::{MemoryError, MemoryResult, io_error};

use super::{MemoryStore, SUMMARY_FORMAT_VERSION, atomic_write};

const MAX_SUMMARY_CHARS: usize = 4_000;

impl MemoryStore {
    /// 读取摘要正文，兼容纯文本摘要和带版本头的摘要。
    pub fn read_summary(&self) -> MemoryResult<Option<String>> {
        self.with_read_lock(|_| self.read_summary_locked())
    }

    pub(super) fn read_summary_locked(&self) -> MemoryResult<Option<String>> {
        let path = &self.paths.summary_path;
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(path, error)),
        };
        let (first_line, rest) = text.split_once('\n').unwrap_or((&text, ""));
        let body = if let Some(header) = first_line
            .trim_end()
            .strip_prefix("<!-- kiana-memory-summary:")
        {
            let version = header
                .strip_suffix("-->")
                .and_then(|value| value.trim().parse::<u32>().ok())
                .ok_or_else(|| {
                    MemoryError::InvalidArgument(format!(
                        "invalid memory summary version header at {}",
                        path.display()
                    ))
                })?;
            if version != SUMMARY_FORMAT_VERSION {
                return Err(MemoryError::UnsupportedFormat {
                    path: path.clone(),
                    version,
                });
            }
            rest
        } else {
            &text
        };
        let body = body.trim();
        Ok((!body.is_empty()).then(|| body.chars().take(MAX_SUMMARY_CHARS).collect()))
    }

    /// 写入 `memory_summary.md`（由抽取整合调用；调用方负责脱敏）。
    pub(crate) fn write_summary(&self, text: &str) -> MemoryResult<()> {
        let _lock = self.lock()?;
        let body = text.trim();
        let mut content = format!("<!-- kiana-memory-summary: {SUMMARY_FORMAT_VERSION} -->\n");
        if !body.is_empty() {
            content.push_str(body);
            content.push('\n');
        }
        atomic_write(&self.paths.summary_path, content.as_bytes())
    }
}
