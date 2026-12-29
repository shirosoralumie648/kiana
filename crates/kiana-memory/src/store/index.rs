use std::fs;
use std::path::{Path, PathBuf};

use crate::entry::{MemoryEntry, MemoryStatus, MemoryVolatility, ReferenceIndex, expiration_at};
use crate::error::{MemoryError, MemoryResult, io_error};
use crate::index::{
    IndexEntry, IndexParseError, ParsedIndex, corrupt_index_error, parse_index, render_index,
    render_index_with_warning,
};
use crate::recall::verify_entry_anchors;
use crate::service::now_millis;

use super::{MemoryStore, StoreRebuildOutcome, StoreSnapshot, atomic_write, backup_file};

// When activities are close in time, prefer memories that can be rechecked against evidence.
const RECHECKABLE_BONUS_MS: u64 = 60 * 60 * 1_000;

impl MemoryStore {
    /// 读取索引快照。索引缺失时返回 revision 0 的空索引。
    pub fn load_snapshot(&self) -> MemoryResult<StoreSnapshot> {
        self.load_snapshot_at(now_millis())
    }

    /// Read the active view as of the supplied time, retaining archived topics for management.
    pub fn load_snapshot_at(&self, now_ms: u64) -> MemoryResult<StoreSnapshot> {
        self.with_read_lock(|back_up_corrupt| self.snapshot_at(now_ms, false, back_up_corrupt))
    }

    pub(crate) fn load_prompt_snapshot(
        &self,
        now_ms: u64,
    ) -> MemoryResult<(StoreSnapshot, Option<String>, Vec<u64>)> {
        self.with_read_lock(|back_up_corrupt| {
            let snapshot = self.snapshot_at(now_ms, true, back_up_corrupt)?;
            let deadlines = snapshot
                .entries
                .iter()
                .map(|row| {
                    let entry = self.read_entry_with_backup(&row.id, back_up_corrupt)?;
                    let fallback = entry
                        .ttl_started_at_ms
                        .or(entry.last_verified_at_ms)
                        .unwrap_or_else(|| self.entry_mtime_ms(&entry.id));
                    Ok(entry.valid_until_ms.unwrap_or(u64::MAX).min(expiration_at(
                        entry.last_verified_at_ms,
                        entry.ttl_started_at_ms,
                        fallback,
                    )))
                })
                .collect::<MemoryResult<Vec<_>>>()?;
            Ok((snapshot, self.read_summary_locked()?, deadlines))
        })
    }

    /// Revocations also apply to a session opened before a write by another client.
    /// The unchanged case requires one bounded index read, without a topic scan.
    pub(crate) fn visible_index(
        &self,
        cached: &crate::service::MemorySnapshot,
        deadlines: &[u64],
        now_ms: u64,
    ) -> MemoryResult<Option<String>> {
        if cached.entries.is_empty() {
            return Ok(None);
        }
        self.with_read_lock(|_| {
            let Some(index) = self.read_index_optional(false)? else {
                return Ok(None);
            };
            if index.revision == cached.revision
                && deadlines.iter().all(|deadline| now_ms < *deadline)
            {
                return Ok(Some(cached.index.clone()));
            }
            let visible = if index.revision == cached.revision {
                None
            } else {
                Some(self.snapshot_at(now_ms, true, false)?.entries)
            };
            let retained: Vec<_> = cached
                .entries
                .iter()
                .zip(deadlines)
                .filter(|(row, deadline)| {
                    now_ms < **deadline
                        && visible.as_ref().is_none_or(|entries| entries.contains(row))
                })
                .map(|(row, _)| row.clone())
                .collect();
            Ok(if retained.is_empty() {
                None
            } else if retained.len() == cached.entries.len() {
                Some(cached.index.clone())
            } else {
                Some(render_index(&retained, cached.revision, &self.config.limits).content)
            })
        })
    }

    fn snapshot_at(
        &self,
        now_ms: u64,
        for_prompt: bool,
        back_up_corrupt: bool,
    ) -> MemoryResult<StoreSnapshot> {
        let ParsedIndex {
            revision,
            mut entries,
            warnings,
        } = self
            .read_index_optional(back_up_corrupt)?
            .unwrap_or_else(|| ParsedIndex {
                revision: 0,
                entries: Vec::new(),
                warnings: Vec::new(),
            });
        entries.retain(|item| {
            match self.read_entry_with_backup(&item.id, back_up_corrupt) {
                Ok(entry) => {
                    !entry.is_withheld_at(now_ms)
                        && self.indexable_at(&entry, now_ms)
                        && (!for_prompt
                            || (entry.preference_scope.is_none()
                                && entry.is_active_at(now_ms)
                                && !entry.requires_reverification
                                && entry.references.is_empty()
                                && entry.state_anchors.is_none()
                                && entry.volatility == MemoryVolatility::Static))
                }
                // Preserve compatibility with index-only files in the management view.
                Err(MemoryError::EntryNotFound(_)) => !for_prompt,
                Err(_) => false,
            }
        });
        let rendered = render_index_with_warning(
            &entries,
            revision,
            &self.config.limits,
            warnings.first().map(String::as_str),
        );
        let truncated = !warnings.is_empty() || rendered.dropped > 0;
        let warnings = if warnings.is_empty() {
            rendered.warning.into_iter().collect()
        } else {
            warnings
        };
        entries.truncate(rendered.entry_count);
        Ok(StoreSnapshot {
            scope: self.paths.scope,
            revision,
            index: rendered.content,
            entries,
            warnings,
            truncated,
        })
    }

    /// 从主题文件重建索引。内容变化时才写入并增加 revision。
    /// 需要权限检查和审计时使用 [`crate::service::MemoryService::rebuild_index_with`]。
    pub fn rebuild_index_with(&self, force: bool) -> MemoryResult<StoreRebuildOutcome> {
        self.rebuild_index_at(now_millis(), force)
    }

    pub(crate) fn rebuild_index_at(
        &self,
        now_ms: u64,
        force: bool,
    ) -> MemoryResult<StoreRebuildOutcome> {
        self.require_existing_scope()?;
        let _lock = self.lock()?;
        let path = &self.paths.index_path;
        let previous = read_optional(path)?;
        let (revision, needs_backup) = match previous.as_deref() {
            None => (0, false),
            Some(bytes) => match parse_index_bytes(path, bytes) {
                Ok(parsed) => (parsed.revision, false),
                Err(MemoryError::CorruptIndex { .. }) => (recover_index_revision(bytes), true),
                Err(MemoryError::UnsupportedFormat { .. }) if force => {
                    (recover_index_revision(bytes), true)
                }
                Err(error) => return Err(error),
            },
        };
        let loaded = self.load_entries_locked()?;
        let scan_errors = loaded.scan_errors(self);
        let mut index_entries = self.index_entries_at(loaded.entries, now_ms);
        let mut rendered = render_index(&index_entries, revision, &self.config.limits);
        let changed = previous.as_deref() != Some(rendered.content.as_bytes());
        let mut backup = None;
        if changed {
            let revision = revision.checked_add(1).ok_or_else(|| {
                MemoryError::InvalidArgument("memory index revision is exhausted".into())
            })?;
            rendered = render_index(&index_entries, revision, &self.config.limits);
            if let Some(bytes) = previous.filter(|_| needs_backup) {
                let mut backup_path = path.as_os_str().to_os_string();
                backup_path.push(".bak");
                let backup_path = PathBuf::from(backup_path);
                atomic_write(&backup_path, &bytes)?;
                backup = Some(backup_path);
            }
            atomic_write(path, rendered.content.as_bytes())?;
        }
        index_entries.truncate(rendered.entry_count);
        Ok(StoreRebuildOutcome {
            snapshot: StoreSnapshot {
                scope: self.paths.scope,
                revision: rendered.revision,
                index: rendered.content,
                entries: index_entries,
                warnings: rendered.warning.into_iter().collect(),
                truncated: rendered.dropped > 0,
            },
            changed,
            backup,
            scan_errors,
        })
    }

    pub(super) fn read_index_optional(
        &self,
        back_up_corrupt: bool,
    ) -> MemoryResult<Option<ParsedIndex>> {
        let path = &self.paths.index_path;
        let Some(bytes) = read_optional(path)? else {
            return Ok(None);
        };
        parse_index_bytes(path, &bytes)
            .map(Some)
            .map_err(|mut error| {
                if let MemoryError::CorruptIndex { backup, .. } = &mut error
                    && back_up_corrupt
                {
                    *backup = backup_file(path);
                }
                error
            })
    }

    pub(super) fn read_index_for_write(&self) -> MemoryResult<Option<ParsedIndex>> {
        self.read_index_optional(self.config.writes_enabled())
    }

    /// Rank before truncation using explicit activity time or the persisted topic's mtime.
    pub(super) fn index_entries(
        &self,
        entries: impl IntoIterator<Item = MemoryEntry>,
    ) -> Vec<IndexEntry> {
        self.index_entries_at(entries, now_millis())
    }

    fn index_entries_at(
        &self,
        entries: impl IntoIterator<Item = MemoryEntry>,
        now_ms: u64,
    ) -> Vec<IndexEntry> {
        let mut ranked: Vec<_> = entries
            .into_iter()
            .filter(|entry| self.indexable_at(entry, now_ms))
            .map(|entry| {
                let activity_ms = entry
                    .last_verified_at_ms
                    .or(entry.updated_at_ms)
                    .or(entry.created_at_ms)
                    .unwrap_or_else(|| self.entry_mtime_ms(&entry.id));
                let recheckable = !entry.references.is_empty()
                    || entry.state_anchors.as_ref().is_some_and(|anchors| {
                        anchors.git_head.is_some() || !anchors.file_sha256s.is_empty()
                    });
                let weight = if recheckable { RECHECKABLE_BONUS_MS } else { 0 };
                let rank = (
                    entry.is_active_at(now_ms),
                    activity_ms.saturating_add(weight),
                    activity_ms,
                );
                let index_entry = IndexEntry {
                    id: entry.id,
                    name: entry.name,
                    description: entry.description,
                    mtype: Some(entry.mtype),
                };
                (rank, index_entry)
            })
            .collect();
        ranked.sort_unstable_by(|(left_rank, left), (right_rank, right)| {
            right_rank
                .cmp(left_rank)
                .then_with(|| left.id.cmp(&right.id))
        });
        ranked.into_iter().map(|(_, entry)| entry).collect()
    }

    fn indexable_at(&self, entry: &MemoryEntry, now_ms: u64) -> bool {
        let fallback = entry
            .ttl_started_at_ms
            .or(entry.last_verified_at_ms)
            .unwrap_or_else(|| self.entry_mtime_ms(&entry.id));
        !entry.is_stale_at(now_ms, fallback)
            && (entry.is_active_at(now_ms)
                // Keep the administrative index reversible at the exact time boundary.
                // snapshot_at filters these rows again before any caller sees them.
                || entry.is_withheld_at(now_ms)
                || (entry.ttl_started_at_ms.is_none() && entry.last_verified_at_ms.is_none()))
    }

    /// Check time and citations against the specified worktree, or the worktree bound to this store.
    pub fn entry_status_at(
        &self,
        entry: &MemoryEntry,
        now_ms: u64,
        workspace: Option<&Path>,
    ) -> MemoryStatus {
        if entry.is_withheld_at(now_ms) {
            return MemoryStatus::Withheld;
        }
        if entry.valid_until_ms.is_some_and(|until| now_ms >= until)
            || entry.is_stale_at(now_ms, self.entry_mtime_ms(&entry.id))
        {
            return MemoryStatus::Expired;
        }
        if !entry.is_active_at(now_ms) {
            return MemoryStatus::Inactive;
        }
        if entry.requires_reverification {
            return MemoryStatus::NeedsReview;
        }
        let fingerprint = workspace
            .is_none()
            .then(|| self.paths.reference_fingerprint())
            .flatten();
        if !verify_entry_anchors(
            entry,
            workspace.or_else(|| self.paths.workspace()),
            fingerprint.as_deref(),
        ) {
            return MemoryStatus::AnchorDrift;
        }
        MemoryStatus::Fresh
    }

    /// Build the inverted index of stored code-reference records and their current revisions.
    pub fn reference_index(&self) -> MemoryResult<ReferenceIndex> {
        let entries = self.list_entries()?;
        Ok(ReferenceIndex::from_entries(&entries))
    }
}

fn read_optional(path: &Path) -> MemoryResult<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(path, error)),
    }
}

fn parse_index_bytes(path: &Path, bytes: &[u8]) -> MemoryResult<ParsedIndex> {
    let text = std::str::from_utf8(bytes).map_err(|error| MemoryError::CorruptIndex {
        path: path.to_path_buf(),
        message: format!("not UTF-8: {error}"),
        backup: None,
    })?;
    parse_index(text).map_err(|error| match error {
        IndexParseError::UnsupportedVersion(version) => MemoryError::UnsupportedFormat {
            path: path.to_path_buf(),
            version,
        },
        error => corrupt_index_error(path.to_path_buf(), error, None),
    })
}

fn recover_index_revision(bytes: &[u8]) -> u64 {
    bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok())
        .find_map(|line| {
            line.trim()
                .strip_prefix("<!-- revision:")?
                .strip_suffix("-->")?
                .trim()
                .parse()
                .ok()
        })
        .unwrap_or(0)
}
