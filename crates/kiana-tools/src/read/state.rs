//! File baselines and filesystem identity checks for each read scope.

mod encoding_state;
mod recording;

pub(in crate::read) use recording::DigestMeta;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use kiana_core::file_read_cache::{DEFAULT_PER_FILE_CHARS, FileReadSnapshot, ReadLineRange};

use super::digest::{fingerprint_bytes, fingerprint_file};
use super::{JsOptionalNumber, LineRange, PriorReadStatus, ReadRecord, RestoreOutcome};
use crate::encoding::DetectedEncoding;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FileIdentity {
    dev: u64,
    ino: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ReadSelection {
    // Standalone tool definitions share the read gate, but may serve different conversations.
    pub(super) tool_id: u64,
    pub(super) offset: JsOptionalNumber,
    pub(super) limit: JsOptionalNumber,
    pub(super) notebook: bool,
}

#[derive(Debug, Clone)]
struct ReadStateEntry {
    record: ReadRecord,
    selection: Option<ReadSelection>,
    excerpt_range: Option<LineRange>,
    /// 读取时的规范化文本（去 BOM、LF），供 edit 判断外部改动是否只发生在目标段之外。
    baseline: Option<String>,
    /// 读取时识别出的编码，供 edit/write 按原编码写回。
    encoding: Option<DetectedEncoding>,
}

/// edit 用的基线：读取记录 + 当时看到的规范化文本（旧快照可能没有文本）。
#[derive(Debug, Clone)]
pub(crate) struct EditBaseline {
    pub(crate) record: ReadRecord,
    pub(crate) content: Option<String>,
    pub(crate) encoding: Option<DetectedEncoding>,
}

/// edit 专用门禁结果：只看内容，不把 mtime/size 变化本身当成拒绝理由。
#[derive(Debug, Clone)]
pub(crate) enum EditPriorRead {
    Ready(EditBaseline),
    Missing,
    Changed(String),
    Unverifiable(String),
    NotText,
}

impl EditPriorRead {
    pub(crate) fn into_parts(self) -> (PriorReadStatus, Option<String>, Option<DetectedEncoding>) {
        match self {
            EditPriorRead::Ready(b) => (PriorReadStatus::Fresh(b.record), b.content, b.encoding),
            EditPriorRead::Missing => (PriorReadStatus::Missing, None, None),
            EditPriorRead::Changed(reason) => (PriorReadStatus::Changed(reason), None, None),
            EditPriorRead::Unverifiable(reason) => {
                (PriorReadStatus::Unverifiable(reason), None, None)
            }
            EditPriorRead::NotText => (PriorReadStatus::NotText, None, None),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ReadStateMap {
    by_identity: HashMap<FileIdentity, ReadStateEntry>,
    by_path: HashMap<PathBuf, FileIdentity>,
    remote: HashMap<PathBuf, ReadStateEntry>,
    recency: Vec<PathBuf>,
    comparison_warned: bool,
}

/// A single session's file baselines and the last selection delivered to its model.
#[derive(Debug, Default)]
pub struct ReadScope {
    inner: Mutex<ReadStateMap>,
    remote: bool,
}

const MAX_READ_RECORDS: usize = 4096;

impl ReadScope {
    pub(super) fn new(remote: bool) -> Self {
        Self {
            remote,
            ..Self::default()
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, ReadStateMap> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 导出最近的读取快照（最多 `limit` 个，按 `captured_at_ms` 从新到旧）。
    ///
    /// 压缩前调用，把结果交给 `kiana-session-core::compaction` 的恢复预算；压缩后由
    /// [`Self::restore_snapshot`] 重新 arm read gate。快照里的 `content_excerpt`
    /// 只用于恢复提示，最多 [`DEFAULT_PER_FILE_CHARS`] 字符。
    pub fn snapshots(&self, limit: usize) -> Vec<FileReadSnapshot> {
        let records: Vec<ReadStateEntry> = {
            let map = self.lock_state();
            let mut entries: Vec<_> = map.by_identity.values().collect();
            entries.sort_by_key(|entry| std::cmp::Reverse(entry.record.captured_at_ms));
            entries.into_iter().take(limit).cloned().collect()
        };
        records
            .into_iter()
            .map(|entry| {
                let record = entry.record;
                // Only buffered reads retain a decoded baseline. A range in the record
                // represents complete lines delivered by read, never a disk prefix.
                let excerpt = entry
                    .selection
                    .and(entry.baseline)
                    .and_then(|baseline| {
                        let range = entry.excerpt_range?;
                        let lines: Vec<_> = baseline
                            .split('\n')
                            .skip(range.start.saturating_sub(1) as usize)
                            .take((range.end - range.start + 1) as usize)
                            .collect();
                        if lines.len() as u64 != range.end - range.start + 1 {
                            return None;
                        }
                        let excerpt = lines.join("\n");
                        (excerpt.chars().count() <= DEFAULT_PER_FILE_CHARS).then_some(excerpt)
                    })
                    .unwrap_or_default();
                FileReadSnapshot {
                    path: record.real_path.clone(),
                    content_hash: record.content_hash,
                    line_count: record.line_count,
                    ranges: entry
                        .excerpt_range
                        .into_iter()
                        .chain(record.ranges.iter().copied())
                        .map(|range| ReadLineRange::new(range.start, range.end))
                        .collect(),
                    text: record.text,
                    captured_at_ms: record.captured_at_ms,
                    content_excerpt: excerpt,
                }
            })
            .collect()
    }

    /// 用压缩前的快照重新 arm read gate。
    ///
    /// 只有当磁盘当前内容与快照指纹一致时才恢复，避免把“模型看过旧版本”伪装成
    /// “看过新版本”。文件缺失/被改动时返回对应 outcome（调用方只 warning，不阻塞
    /// 压缩）；未恢复的路径会被写入门禁拒绝，直到模型重新 `read`。
    pub fn restore_snapshot(&self, snapshot: &FileReadSnapshot) -> RestoreOutcome {
        if self.remote {
            return RestoreOutcome::Unverifiable(
                "Remote snapshots require a fresh read".to_owned(),
            );
        }
        let digest = match fingerprint_file(&snapshot.path) {
            Ok(digest) => digest,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return RestoreOutcome::Missing;
            }
            Err(error) => return RestoreOutcome::Unverifiable(error.to_string()),
        };
        if digest.hash != snapshot.content_hash {
            return RestoreOutcome::Changed(snapshot.path.display().to_string());
        }
        let ranges = snapshot
            .ranges
            .iter()
            .map(|range| LineRange::new(range.start, range.end))
            .collect();
        let line_count = if snapshot.text {
            snapshot.line_count
        } else {
            0
        };
        match self.store_digest(
            &snapshot.path,
            digest.hash,
            line_count,
            ranges,
            snapshot.text,
            None,
        ) {
            Some(_) => RestoreOutcome::Restored,
            None => RestoreOutcome::Unverifiable("read record was not storable".to_string()),
        }
    }

    /// 记录一次成功读取。
    ///
    /// `contents` 是读取到的**原始字节**（文本分支含 BOM/非法 UTF-8 也按原样哈希）；
    /// `ranges` 是模型实际看到的行范围；`text` 表示内容可作为文本编辑。路径不存在、
    /// 不是普通文件、或文件系统不提供 inode（`ino == 0`）时不记录（写入门禁随后会
    /// fail-closed）。
    pub fn record_read(
        &self,
        absolute_path: &Path,
        contents: &[u8],
        ranges: Vec<LineRange>,
        text: bool,
    ) -> Option<ReadRecord> {
        self.store(absolute_path, contents, ranges, text, None)
            .map(|(record, _)| record)
    }

    /// 便捷入口：按「整文件文本读取」记录（测试与工具辅助用）。
    pub fn record_full_read(&self, absolute_path: &Path) -> Option<ReadRecord> {
        let contents = std::fs::read(absolute_path).ok()?;
        let line_count = encoding_state::decoded_line_count(&contents);
        self.record_read(
            absolute_path,
            &contents,
            vec![LineRange::new(1, line_count)],
            true,
        )
    }

    /// 记录一次成功写入。
    ///
    /// 写出的字节成为新的基线；`full` 为真时记录覆盖整个文件（`write` 或读记录已覆盖
    /// 全文件时的 `edit`），否则只清空范围、要求后续操作重新 `read`。
    pub fn record_write(
        &self,
        absolute_path: &Path,
        contents: &[u8],
        full: bool,
    ) -> Option<ReadRecord> {
        let line_count = encoding_state::decoded_line_count(contents);
        let ranges = if full {
            vec![LineRange::new(1, line_count)]
        } else {
            Vec::new()
        };
        self.record_read(absolute_path, contents, ranges, true)
    }

    /// 记录一次**部分覆盖**的写入。
    ///
    /// `ranges` 是这次写入真正让模型看到的**新文件**行范围（1-based、闭区间）；只
    /// 有这些行会被视为已读，其余行仍需重新 `read` 才能编辑。`apply_patch` 用它把
    /// 补丁里的新增行登记为已读，避免“刚改完马上 edit 同一行”被误拒，同时不放开
    /// 补丁从未涉及的区域。
    pub fn record_write_ranges(
        &self,
        absolute_path: &Path,
        contents: &[u8],
        ranges: Vec<LineRange>,
    ) -> Option<ReadRecord> {
        self.record_read(absolute_path, contents, ranges, true)
    }

    pub(super) fn store(
        &self,
        absolute_path: &Path,
        contents: &[u8],
        ranges: Vec<LineRange>,
        text: bool,
        selection: Option<ReadSelection>,
    ) -> Option<(ReadRecord, bool)> {
        self.store_detected(absolute_path, contents, ranges, text, selection, None)
    }

    /// 检查写入门禁。
    ///
    /// 顺序固定：先解析真实路径（符号链接/大小写），再 stat，再比较文件身份与
    /// `(mtime, size, content hash)`。任何无法验证的情况都返回拒绝信号，绝不默认放行。
    pub fn check_prior_read(&self, absolute_path: &Path) -> PriorReadStatus {
        let real_path = match kiana_sandbox::resolve_real_path(absolute_path) {
            Ok(path) => path,
            Err(error) => {
                return PriorReadStatus::Unverifiable(format!(
                    "cannot resolve {}: {error}",
                    absolute_path.display()
                ));
            }
        };
        let (metadata, (dev, ino)) = match metadata_with_identity(&real_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let map = self.lock_state();
                return if map.by_path.contains_key(&real_path) {
                    PriorReadStatus::Changed("the file disappeared after it was read".to_string())
                } else {
                    PriorReadStatus::Missing
                };
            }
            Err(error) => {
                return PriorReadStatus::Unverifiable(format!(
                    "cannot stat {}: {error}",
                    real_path.display()
                ));
            }
        };
        if !metadata.is_file() {
            return PriorReadStatus::Unverifiable(format!(
                "{} is not a regular file",
                real_path.display()
            ));
        }
        if ino == 0 {
            return PriorReadStatus::Unverifiable(format!(
                "{} does not expose a verifiable inode identity",
                real_path.display()
            ));
        }
        let identity = FileIdentity { dev, ino };
        let (record, path_known) = {
            let map = self.lock_state();
            (
                map.by_identity
                    .get(&identity)
                    .map(|entry| entry.record.clone()),
                map.by_path.contains_key(&real_path),
            )
        };
        let Some(record) = record else {
            return if path_known {
                PriorReadStatus::Changed(
                    "the file was replaced since it was read (inode changed)".to_string(),
                )
            } else {
                PriorReadStatus::Missing
            };
        };

        if record.size != metadata.len() {
            return PriorReadStatus::Changed(format!(
                "size changed from {} to {} bytes",
                record.size,
                metadata.len()
            ));
        }
        let current_mtime = metadata.modified().ok();
        if record.mtime != current_mtime {
            return PriorReadStatus::Changed("mtime changed".to_string());
        }
        let digest = match fingerprint_file(&real_path) {
            Ok(digest) => digest,
            Err(error) => {
                return PriorReadStatus::Unverifiable(format!(
                    "cannot read {} to verify its content: {error}",
                    real_path.display()
                ));
            }
        };
        if digest.hash != record.content_hash {
            return PriorReadStatus::Changed("content hash changed".to_string());
        }
        if !record.text {
            return PriorReadStatus::NotText;
        }
        PriorReadStatus::Fresh(record)
    }

    /// edit 专用门禁：按内容基线找到上次读取，跳过 mtime/size 严格比较；文件只被
    /// touch、或别处被改动但目标段仍在时由调用方继续判断，找不到记录仍 fail-closed。
    pub(crate) fn edit_prior_read(&self, absolute_path: &Path) -> EditPriorRead {
        let real_path = match kiana_sandbox::resolve_real_path(absolute_path) {
            Ok(path) => path,
            Err(error) => {
                return EditPriorRead::Unverifiable(format!(
                    "cannot resolve {}: {error}",
                    absolute_path.display()
                ));
            }
        };
        let (metadata, (dev, ino)) = match metadata_with_identity(&real_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let gone = self.lock_state().by_path.contains_key(&real_path);
                return if gone {
                    EditPriorRead::Changed("the file disappeared after it was read".to_string())
                } else {
                    EditPriorRead::Missing
                };
            }
            Err(error) => {
                let reason = format!("cannot stat {}: {error}", real_path.display());
                return EditPriorRead::Unverifiable(reason);
            }
        };
        if !metadata.is_file() {
            let reason = format!("{} is not a regular file", real_path.display());
            return EditPriorRead::Unverifiable(reason);
        }
        if ino == 0 {
            let reason = format!(
                "{} does not expose a verifiable inode identity",
                real_path.display()
            );
            return EditPriorRead::Unverifiable(reason);
        }
        let identity = FileIdentity { dev, ino };
        let map = self.lock_state();
        let entry = map.by_identity.get(&identity).or_else(|| {
            map.by_path
                .get(&real_path)
                .and_then(|identity| map.by_identity.get(identity))
        });
        let Some(entry) = entry else {
            return if map.by_path.contains_key(&real_path) {
                EditPriorRead::Changed(
                    "the file was replaced since it was read (inode changed)".to_string(),
                )
            } else {
                EditPriorRead::Missing
            };
        };
        if !entry.record.text {
            return EditPriorRead::NotText;
        }
        EditPriorRead::Ready(EditBaseline {
            record: entry.record.clone(),
            content: entry.baseline.clone(),
            encoding: entry.encoding,
        })
    }

    /// 让某个路径的读记录失效（成功写入、压缩删除 read 结果、外部删除时调用）。
    pub fn invalidate(&self, absolute_path: &Path) {
        if self.remote {
            self.lock_state().remote.remove(absolute_path);
            return;
        }
        let real_path = kiana_sandbox::resolve_real_path(absolute_path)
            .unwrap_or_else(|_| absolute_path.to_path_buf());
        let mut map = self.lock_state();
        map.recency.retain(|path| path != &real_path);
        let mut identities: Vec<FileIdentity> = Vec::new();
        if let Some(identity) = map.by_path.remove(&real_path) {
            identities.push(identity);
        }
        identities.extend(
            map.by_identity
                .iter()
                .filter(|(_, entry)| entry.record.real_path == real_path)
                .map(|(identity, _)| *identity),
        );
        for identity in identities {
            map.by_identity.remove(&identity);
        }
    }

    /// 清空全部记录（测试/会话关闭）。
    pub fn clear(&self) {
        let mut map = self.lock_state();
        map.by_identity.clear();
        map.by_path.clear();
        map.remote.clear();
        map.recency.clear();
        map.comparison_warned = false;
    }

    /// 当前记录数（诊断/测试）。
    pub fn len(&self) -> usize {
        let state = self.lock_state();
        state.by_identity.len() + state.remote.len()
    }

    pub(super) fn fork(&self) -> Self {
        let mut snapshot = self.lock_state().clone();
        // An inherited baseline does not prove that the child received the parent's output.
        for entry in snapshot
            .by_identity
            .values_mut()
            .chain(snapshot.remote.values_mut())
        {
            entry.selection = None;
            entry.excerpt_range = None;
        }
        Self {
            inner: Mutex::new(snapshot),
            remote: self.remote,
        }
    }

    pub(super) fn replace(&self, snapshot: Self) {
        *self.lock_state() = snapshot
            .inner
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// 当前 Unix 毫秒；用于读记录的恢复排序。
fn now_epoch_millis() -> i64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn normalize_ranges(ranges: Vec<LineRange>, line_count: u64) -> Vec<LineRange> {
    let mut normalized = Vec::with_capacity(ranges.len());
    for range in ranges {
        if line_count == 0 {
            continue;
        }
        let start = range.start.max(1);
        let end = range.end.min(line_count);
        if start <= end {
            merge_range(&mut normalized, LineRange::new(start, end));
        }
    }
    normalized
}

/// 插入并合并相邻/重叠范围。
fn merge_range(ranges: &mut Vec<LineRange>, range: LineRange) {
    ranges.push(range);
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<LineRange> = Vec::with_capacity(ranges.len());
    for range in ranges.drain(..) {
        match merged.last_mut() {
            Some(last) if range.start <= last.end.saturating_add(1) => {
                last.end = last.end.max(range.end);
            }
            _ => merged.push(range),
        }
    }
    *ranges = merged;
}

#[cfg(not(windows))]
fn metadata_with_identity(path: &Path) -> std::io::Result<(std::fs::Metadata, (u64, u64))> {
    let metadata = std::fs::symlink_metadata(path)?;
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let identity = (0, 0);
    Ok((metadata, identity))
}

#[cfg(windows)]
fn metadata_with_identity(path: &Path) -> std::io::Result<(std::fs::Metadata, (u64, u64))> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
    };

    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the open handle and info provides writable output storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((
        file.metadata()?,
        (
            u64::from(info.dwVolumeSerialNumber),
            u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        ),
    ))
}

#[cfg(all(test, windows))]
mod tests {
    use super::metadata_with_identity;

    #[test]
    fn windows_identity_matches_hardlinks() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::write(&first, "data").unwrap();
        std::fs::hard_link(&first, &second).unwrap();
        let (_, identity) = metadata_with_identity(&first).unwrap();
        assert_ne!(identity.1, 0);
        assert_eq!(identity, metadata_with_identity(&second).unwrap().1);
    }
}
