use std::fs;

use crate::error::{MemoryError, MemoryResult, io_error};

use super::{MemoryStore, SUMMARY_FORMAT_VERSION};

pub(super) const MAX_SUMMARY_CHARS: usize = 4_000;

impl MemoryStore {
    /// 读取摘要正文，兼容纯文本摘要和带版本头的摘要。
    pub fn read_summary(&self) -> MemoryResult<Option<String>> {
        self.with_read_lock(|_| self.read_summary_locked())
    }

    pub(super) fn read_summary_locked(&self) -> MemoryResult<Option<String>> {
        let Some(body) = self.summary_text_locked()? else {
            return Ok(None);
        };
        let all = self.load_entries_with_backups(false)?;
        let now = crate::service::now_millis();
        // No summary attribution is used to apply preferences across turns.
        if all
            .entries
            .iter()
            .any(|entry| entry.preference_scope.is_some())
        {
            return Ok(None);
        }
        if body.lines().next() == Some(super::overview::REFERENCES) {
            let (rendered, _) = self.resolve_overview_locked(&body, &all.entries, now);
            return Ok((!rendered.is_empty()).then_some(rendered));
        }
        // A legacy overview has no proof of which sources it contains.
        if !all.blocked.is_empty() || all.entries.iter().any(|entry| entry.is_withheld_at(now)) {
            return Ok(None);
        }
        Ok(Some(body.chars().take(MAX_SUMMARY_CHARS).collect()))
    }

    pub(super) fn summary_text_locked(&self) -> MemoryResult<Option<String>> {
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
        Ok((!body.is_empty()).then(|| body.to_owned()))
    }

    /// The tombstone journal only grows. Capture its length before extraction and
    /// compare under the write lease before publishing a summary derived from old data.
    pub(crate) fn deletion_generation(&self) -> MemoryResult<u64> {
        self.with_read_lock(|_| self.deletion_generation_locked())
    }

    fn deletion_generation_locked(&self) -> MemoryResult<u64> {
        let path = &self.paths.tombstone_path;
        match fs::metadata(path) {
            Ok(metadata) => Ok(metadata.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(io_error(path, error)),
        }
    }

    pub(crate) fn write_summary(
        &self,
        text: &str,
        generation: u64,
        audit: impl FnOnce() -> MemoryResult<()>,
    ) -> MemoryResult<()> {
        let _lock = self.lock()?;
        if generation != self.deletion_generation_locked()? {
            return Err(MemoryError::InvalidArgument(
                "Memory was removed during extraction. Discarding the stale summary.".into(),
            ));
        }
        let local;
        let body = if text == super::VERIFIED_OVERVIEW {
            local = self.reference_summary_locked()?;
            local.as_str()
        } else {
            text.trim()
        };
        let mut content = format!("<!-- kiana-memory-summary: {SUMMARY_FORMAT_VERSION} -->\n");
        if !body.is_empty() {
            content.push_str(body);
            content.push('\n');
        }
        super::write_batch::commit_topics_with_audit(
            &self.paths,
            std::collections::BTreeMap::from([(
                self.paths.summary_path.clone(),
                Some(content.into_bytes()),
            )]),
            || Ok(()),
            |()| audit(),
        )
    }
}
