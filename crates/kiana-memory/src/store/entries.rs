use std::collections::BTreeMap;
use std::fs;

use crate::entry::{MemoryEntry, is_valid_id};
use crate::error::{MemoryError, MemoryResult, io_error};

use super::{MemoryStore, ScanError, backup_file};

#[derive(Default)]
pub(super) struct LoadedEntries {
    pub(super) entries: Vec<MemoryEntry>,
    pub(super) blocked: BTreeMap<String, MemoryError>,
}

impl LoadedEntries {
    pub(super) fn scan_errors(&self, store: &MemoryStore) -> Vec<ScanError> {
        self.blocked
            .iter()
            .map(|(id, error)| ScanError {
                path: store.paths.entry_path(id),
                message: error.to_string(),
            })
            .collect()
    }
}

impl MemoryStore {
    /// 读取单个条目；`id` 必须是合法 slug。
    pub fn read_entry(&self, id: &str) -> MemoryResult<MemoryEntry> {
        self.with_read_lock(|back_up_corrupt| self.read_entry_with_backup(id, back_up_corrupt))
    }

    pub(super) fn read_entry_with_backup(
        &self,
        id: &str,
        back_up_corrupt: bool,
    ) -> MemoryResult<MemoryEntry> {
        if !is_valid_id(id) {
            return Err(MemoryError::InvalidArgument(format!(
                "invalid entry id `{id}`"
            )));
        }
        let path = self.paths.entry_path(id);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                MemoryError::EntryNotFound(id.to_string())
            } else {
                io_error(&path, error)
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(MemoryError::InvalidArgument(format!(
                "refusing to read symlinked memory entry `{id}`"
            )));
        }
        if !metadata.is_file() {
            return Err(MemoryError::InvalidArgument(format!(
                "memory entry `{id}` is not a regular file"
            )));
        }
        let bytes = fs::read(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                MemoryError::EntryNotFound(id.to_string())
            } else {
                io_error(&path, error)
            }
        })?;
        MemoryEntry::from_topic_bytes(&bytes, id).map_err(|message| MemoryError::CorruptEntry {
            backup: back_up_corrupt.then(|| backup_file(&path)).flatten(),
            path,
            message,
        })
    }

    pub(crate) fn entry_mtime_ms(&self, id: &str) -> u64 {
        fs::symlink_metadata(self.paths.entry_path(id))
            .and_then(|metadata| metadata.modified())
            .map_or(0, super::manifest::system_time_millis)
    }

    /// 读取可用条目（按 id 排序）。单个坏条目不会中断扫描。
    pub fn list_entries(&self) -> MemoryResult<Vec<MemoryEntry>> {
        self.with_read_lock(|back_up_corrupt| {
            let mut entries = self.load_entries_with_backups(back_up_corrupt)?.entries;
            entries.sort_by(|left, right| left.id.cmp(&right.id));
            Ok(entries)
        })
    }

    pub(super) fn load_entries_locked(&self) -> MemoryResult<LoadedEntries> {
        self.load_entries_with_backups(self.config.writes_enabled())
    }

    pub(crate) fn inspect_entries(&self) -> MemoryResult<(Vec<MemoryEntry>, Vec<ScanError>)> {
        self.with_read_lock(|_| {
            let mut loaded = self.load_entries_with_backups(false)?;
            let errors = loaded.scan_errors(self);
            loaded
                .entries
                .sort_unstable_by(|left, right| left.id.cmp(&right.id));
            Ok((loaded.entries, errors))
        })
    }

    pub(super) fn load_entries_with_backups(
        &self,
        back_up_corrupt: bool,
    ) -> MemoryResult<LoadedEntries> {
        let entries = match fs::read_dir(&self.paths.topics_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LoadedEntries::default());
            }
            Err(error) => return Err(io_error(&self.paths.topics_dir, error)),
        };
        let mut result = LoadedEntries::default();
        for item in entries {
            let item = item.map_err(|error| io_error(&self.paths.topics_dir, error))?;
            let path = item.path();
            if path.extension().is_none_or(|extension| extension != "md") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            if !is_valid_id(stem) {
                continue;
            }
            match self.read_entry_with_backup(stem, back_up_corrupt) {
                Ok(entry) => result.entries.push(entry),
                Err(MemoryError::EntryNotFound(_)) => {}
                Err(error) => {
                    result.blocked.insert(stem.to_owned(), error);
                }
            }
        }
        Ok(result)
    }
}
