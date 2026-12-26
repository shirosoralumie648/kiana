use std::fs;

use serde::Serialize;

use crate::error::{MemoryError, MemoryResult, io_error};

use super::{MemoryStore, SUMMARY_FORMAT_VERSION};

pub(super) const MAX_SUMMARY_CHARS: usize = 4_000;

/// 当前摘要能否附加到本轮请求，以及不能附加的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryAttachment {
    /// 摘要可附加。
    Attached,
    /// 尚未生成摘要。
    NotGenerated,
    /// 任一记忆带有范围偏好，整份摘要暂停附加。
    PreferenceScope,
    /// 带引用的摘要已没有可用正文（来源过期、变更或失效）。
    StaleReferences,
    /// 旧的无引用摘要存在停用或不可读来源。
    WithheldSources,
    /// 摘要版本头不受支持。
    UnsupportedVersion,
    /// 摘要版本头无效或文件不可读。
    Unreadable,
}

pub(super) struct SummaryProjection {
    pub(super) attachment: SummaryAttachment,
    /// 核对用的正文投影；带引用的总览即使暂停附加也会返回渲染结果。
    pub(super) text: String,
    pub(super) stale_links: usize,
}

impl SummaryProjection {
    fn paused(attachment: SummaryAttachment) -> Self {
        Self {
            attachment,
            text: String::new(),
            stale_links: 0,
        }
    }
}

impl MemoryStore {
    /// 读取摘要正文，兼容纯文本摘要和带版本头的摘要。
    pub fn read_summary(&self) -> MemoryResult<Option<String>> {
        self.with_read_lock(|_| self.read_summary_locked())
    }

    /// 查看摘要当前能否附加到本轮请求，以及暂停附加的原因。
    pub fn summary_attachment(&self) -> MemoryResult<SummaryAttachment> {
        self.with_read_lock(|_| {
            let loaded = self.load_entries_with_backups(false)?;
            let now = crate::service::now_millis();
            Ok(self.summary_projection_locked(&loaded, now)?.attachment)
        })
    }

    pub(super) fn read_summary_locked(&self) -> MemoryResult<Option<String>> {
        let Some(body) = self.summary_text_locked()? else {
            return Ok(None);
        };
        let all = self.load_entries_with_backups(false)?;
        let now = crate::service::now_millis();
        let projection = self.project_summary_locked(&body, &all, now);
        Ok((projection.attachment == SummaryAttachment::Attached).then_some(projection.text))
    }

    pub(super) fn summary_projection_locked(
        &self,
        loaded: &super::entries::LoadedEntries,
        now: u64,
    ) -> MemoryResult<SummaryProjection> {
        match self.summary_text_locked() {
            Ok(Some(body)) => Ok(self.project_summary_locked(&body, loaded, now)),
            Ok(None) => Ok(SummaryProjection::paused(SummaryAttachment::NotGenerated)),
            Err(MemoryError::UnsupportedFormat { .. }) => Ok(SummaryProjection::paused(
                SummaryAttachment::UnsupportedVersion,
            )),
            Err(MemoryError::InvalidArgument(_)) => {
                Ok(SummaryProjection::paused(SummaryAttachment::Unreadable))
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn project_summary_locked(
        &self,
        body: &str,
        loaded: &super::entries::LoadedEntries,
        now: u64,
    ) -> SummaryProjection {
        // No summary attribution is used to apply preferences across turns.
        let has_preference = loaded
            .entries
            .iter()
            .any(|entry| entry.preference_scope.is_some());
        if body.lines().next() == Some(super::overview::REFERENCES) {
            // 核对报告仍要看到总览收录了哪些来源；是否暂停附加单独记录。
            let (rendered, stale_links) = self.resolve_overview_locked(body, &loaded.entries, now);
            let attachment = if has_preference {
                SummaryAttachment::PreferenceScope
            } else if rendered.is_empty() {
                SummaryAttachment::StaleReferences
            } else {
                SummaryAttachment::Attached
            };
            return SummaryProjection {
                attachment,
                text: rendered,
                stale_links,
            };
        }
        if has_preference {
            return SummaryProjection::paused(SummaryAttachment::PreferenceScope);
        }
        // A legacy overview has no proof of which sources it contains.
        if !loaded.blocked.is_empty()
            || loaded.entries.iter().any(|entry| entry.is_withheld_at(now))
        {
            return SummaryProjection::paused(SummaryAttachment::WithheldSources);
        }
        SummaryProjection {
            attachment: SummaryAttachment::Attached,
            text: body.chars().take(MAX_SUMMARY_CHARS).collect(),
            stale_links: 0,
        }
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
