//! Writes the session journal and validates its on-disk identity.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::session_writer_lease::{SessionWriterLease, SessionWriterLeaseError};

use super::super::file_backup::create_session_backup;
use super::super::jsonl::{load_stored_entries_from_file, parse_session_entry_value};
use super::super::stored_entry::StoredFileEntry;
use super::super::{FileEntry, SessionEntry, SessionManagerError, node_fs_error};
use super::{LeafPointer, SessionManager};

impl SessionManager {
    /// 为一个**已存在**的会话文件获取 writer lease；新会话在第一次写入时再取，
    /// 避免为从未落盘的会话留下锁文件。
    pub fn acquire_existing_writer_lease(&mut self) -> Result<(), SessionManagerError> {
        if self.read_only {
            return Ok(());
        }
        if self.persist
            && self
                .session_file
                .as_deref()
                .is_some_and(|path| Path::new(path).exists())
        {
            self.ensure_writer_lease()?;
        }
        Ok(())
    }

    /// 确保当前会话文件有 writer lease。
    ///
    /// 必须在修改 `file_entries`/`by_id`/`leaf_id` **之前**调用。进程内多个 manager
    /// 共享同一把 lease；跨进程第二个持有者得到 [`SessionManagerError::SessionBusy`]。
    pub(super) fn ensure_writer_lease(&mut self) -> Result<(), SessionManagerError> {
        if !self.persist {
            return Ok(());
        }
        let Some(session_file) = self.session_file.clone() else {
            return Ok(());
        };
        if self.read_only {
            return Err(SessionManagerError::ReadOnly { path: session_file });
        }
        let key = crate::session_writer_lease::lease_key(Path::new(&session_file));
        if self
            .writer_lease
            .as_ref()
            .is_some_and(|lease| lease.key() == key)
        {
            return Ok(());
        }
        let lease = SessionWriterLease::acquire_for_session(
            Path::new(&session_file),
            (!self.session_id.is_empty()).then_some(self.session_id.as_str()),
        )
        .map_err(lease_error_to_session_error)?;
        self.writer_lease = Some(lease);
        Ok(())
    }

    /// 在持锁且尚未修改内存前观察磁盘身份；外部 append/rewrite 时 adopt 其条目。
    ///
    /// 行为矩阵：
    /// - 上次不存在、现在不存在：继续（新会话尚未落盘）。
    /// - 上次未观察到文件、现在存在：adopt（header id 必须相同）。
    /// - 上次存在、现在不存在：返回 `SessionFileMissing`，不复活文件。
    /// - 两次都存在但身份变化：adopt 外部条目；长度变为 0 视为截断冲突。
    pub(super) fn refresh_file_identity(&mut self) -> Result<(), SessionManagerError> {
        if !self.persist {
            return Ok(());
        }
        let Some(session_file) = self.session_file.clone() else {
            return Ok(());
        };
        let current = stat_session_file(&session_file)?;
        if self.file_identity.as_ref() == Some(&current) {
            return Ok(());
        }
        match current {
            SessionFileIdentity::Absent
                if self.flushed
                    || matches!(
                        self.file_identity,
                        Some(SessionFileIdentity::Present { .. })
                    ) =>
            {
                return Err(SessionManagerError::SessionFileMissing { path: session_file });
            }
            SessionFileIdentity::Absent => {}
            SessionFileIdentity::Present { len: 0, .. } => {
                return Err(SessionManagerError::SessionFileConflict {
                    path: session_file,
                    reason: "file was truncated to zero bytes".to_string(),
                });
            }
            SessionFileIdentity::Present { .. } => self.adopt_entries_from_disk(&session_file)?,
        }
        self.file_identity = Some(current);
        Ok(())
    }

    /// 从磁盘重新装载条目并重建索引；只接受同 session id 的文件。
    pub(super) fn adopt_entries_from_disk(
        &mut self,
        path: &str,
    ) -> Result<(), SessionManagerError> {
        self.invalidate_projection();
        let entries = load_stored_entries_from_file(path)?;
        let Some(header) = entries.iter().find(|entry| entry.kind() == "session") else {
            return Err(SessionManagerError::SessionFileConflict {
                path: path.to_string(),
                reason: "file has no session header".to_string(),
            });
        };
        if header.id() != self.session_id {
            return Err(SessionManagerError::SessionFileConflict {
                path: path.to_string(),
                reason: "header session id changed".to_string(),
            });
        }
        // A named session may be replaced by another file with the same public ID.
        // Its Work store is bound at startup, so adopting a different owner would
        // append this session's history to the other project's transcript.
        if header.to_json_value().get("workStorageId")
            != self.get_header_json().get("workStorageId")
        {
            return Err(SessionManagerError::SessionFileConflict {
                path: path.to_string(),
                reason: "header Work storage identity changed".to_string(),
            });
        }
        let selected = self.leaf_selected.then(|| self.leaf_id.clone());
        if let Some(LeafPointer::Id(id)) = &selected
            && !entries.iter().any(|entry| entry.string_id() == Some(id))
        {
            return Err(SessionManagerError::SessionFileConflict {
                path: path.to_string(),
                reason: "selected branch no longer exists".to_string(),
            });
        }
        let old_version = entries
            .iter()
            .find(|entry| entry.kind() == "session")
            .map(super::super::migration::stored_session_version);
        self.file_entries = entries;
        self.needs_migration = false;
        if self.read_only
            && old_version.is_some_and(|version| {
                version < super::super::CURRENT_SESSION_VERSION || version.is_nan()
            })
            && super::super::migration::migrate_stored_to_current_version(&mut self.file_entries)
        {
            self.needs_migration = true;
        }
        self.build_index();
        if let Some(leaf) = selected {
            self.leaf_id = leaf;
            self.leaf_selected = true;
        }
        self.flushed = true;
        Ok(())
    }
    /// 写入成功后刷新文件身份；路径消失视为冲突。
    fn update_file_identity_after_write(&mut self, path: &str) -> Result<(), SessionManagerError> {
        let identity = stat_session_file(path)?;
        if matches!(identity, SessionFileIdentity::Absent) {
            return Err(SessionManagerError::SessionFileMissing {
                path: path.to_string(),
            });
        }
        self.file_identity = Some(identity);
        Ok(())
    }
    /// 迁移重写前的备份：把当前会话文件复制成同目录的 `<session>.bak-<UTC 时间戳>`。
    ///
    /// 只在“持久化且磁盘上已有该文件”时执行；不存在文件时无事可备。复制走同目录临时
    /// 文件 + `rename`（见 [`write_bytes_atomically`](super::super::file_backup::write_bytes_atomically)），失败返回
    /// [`SessionManagerError::SessionBackupFailed`]，调用方必须中止迁移。
    pub(super) fn backup_before_migration(&self) -> Result<(), SessionManagerError> {
        if !self.persist {
            return Ok(());
        }
        let Some(session_file) = &self.session_file else {
            return Ok(());
        };
        if !Path::new(session_file).exists() {
            return Ok(());
        }
        create_session_backup(session_file)?;
        Ok(())
    }

    /// `_rewriteFile`：清空并重写整个文件（迁移与分支切分使用）。
    ///
    /// 每条记录一行，写完所有条目后原子替换文件。
    pub(super) fn rewrite_file(&mut self) -> Result<(), SessionManagerError> {
        self.with_refreshed_writer(Self::rewrite_current_file)
    }

    /// 调用方持有已采纳磁盘状态的写入锁。
    pub(super) fn rewrite_current_file(&mut self) -> Result<(), SessionManagerError> {
        if !self.persist {
            return Ok(());
        }
        let Some(session_file) = self.session_file.clone() else {
            return Ok(());
        };
        // 在租约指向的文件上替换，保留调用方路径中的会话软链接。
        let path = self
            .writer_lease
            .as_ref()
            .map_or_else(|| Path::new(&session_file), SessionWriterLease::key);
        cleanup_stale_session_temps(path);
        let temp_path = atomic_temp_path(path);
        let result = (|| -> Result<(), SessionManagerError> {
            let temp_display = temp_path.to_string_lossy();
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            let file = options
                .open(&temp_path)
                .map_err(|error| node_fs_error(error, "open", &temp_display))?;
            let mut writer = std::io::BufWriter::new(file);
            for entry in &self.file_entries {
                writer.write_all(entry.json_string().as_bytes())?;
                writer.write_all(b"\n")?;
            }
            writer.flush()?;
            writer
                .get_ref()
                .sync_all()
                .map_err(|error| node_fs_error(error, "fsync", &temp_display))?;
            // Keep the staged handle alive until its published identity has been
            // checked; a selected-session migration must not adopt a replacement.
            let staged_file = writer.into_inner().map_err(|error| error.into_error())?;
            if let Ok(metadata) = std::fs::metadata(path) {
                let _ = std::fs::set_permissions(&temp_path, metadata.permissions());
            }
            let published = self
                .selected_snapshot
                .as_ref()
                .map(|_| super::super::SessionFileSnapshot::from_file(&staged_file))
                .transpose()?;
            std::fs::rename(&temp_path, path)
                .map_err(|error| node_fs_error(error, "rename", &session_file))?;
            if let Some(snapshot) = published {
                Self::verify_selection_snapshot(&session_file, &snapshot)?;
                self.selected_snapshot = Some(snapshot);
            }
            sync_parent_dir(path);
            Ok(())
        })();
        if let Err(error) = result {
            let _ = std::fs::remove_file(&temp_path);
            return Err(error);
        }
        self.update_file_identity_after_write(&session_file)?;
        Ok(())
    }
    /// Publish a complete branch selection while holding the refreshed writer lock.
    pub(super) fn publish_branch_selection(
        &mut self,
        entry: &StoredFileEntry,
    ) -> Result<(), SessionManagerError> {
        let Some(path) = self.writer_lease.as_ref().map(SessionWriterLease::key) else {
            return Ok(());
        };
        if !self.flushed {
            // An unopened conversation has no journal for a later resume to find.
            return Ok(());
        }
        let display = path.to_string_lossy();
        let conflict = |reason: &str| SessionManagerError::SessionFileConflict {
            path: display.to_string(),
            reason: reason.to_owned(),
        };
        let mut source =
            std::fs::File::open(path).map_err(|error| node_fs_error(error, "open", &display))?;
        let metadata = source.metadata()?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(conflict("expected a nonempty session journal"));
        }
        #[cfg(unix)]
        {
            if metadata.nlink() != 1 {
                return Err(conflict("session journal has multiple hard links"));
            }
            // Copying mode bits from a shared file can turn its ACL mask into
            // plain group permissions on the replacement inode.
            if metadata.permissions().mode() & 0o7077 != 0 {
                return Err(conflict(
                    "branch selection requires a private session journal",
                ));
            }
        }
        #[cfg(windows)]
        if windows_branch_safety::link_count(&source)? != 1 {
            return Err(conflict("session journal has multiple hard links"));
        }
        let identity = file_identity_from_metadata(&metadata);
        if self.file_identity.as_ref() != Some(&identity) {
            return Err(conflict(
                "session journal changed before selecting a branch",
            ));
        }

        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        cleanup_stale_session_temps(path);
        let mut staged = tempfile::Builder::new()
            .prefix(&session_temp_prefix(path))
            .tempfile_in(parent)?;
        #[cfg(unix)]
        {
            let stage_metadata = staged.as_file().metadata()?;
            if metadata.uid() != stage_metadata.uid() || metadata.gid() != stage_metadata.gid() {
                return Err(conflict("session journal ownership would change"));
            }
        }
        source.seek(SeekFrom::End(-1))?;
        let mut last = [0u8];
        source.read_exact(&mut last)?;
        source.rewind()?;
        if last[0] == b'\n' {
            std::io::copy(&mut source, staged.as_file_mut())?;
        } else {
            // Accept old journals whose final valid entry lacks a newline, but
            // do not turn an interrupted write into a permanent interior line.
            let mut reader = BufReader::new(&mut source);
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line)? != 0 {
                if !line.ends_with(b"\n") {
                    let tail = String::from_utf8_lossy(&line);
                    if !tail.trim().is_empty() && parse_session_entry_value(&tail).is_none() {
                        return Err(conflict("session journal ends in an incomplete entry"));
                    }
                    line.push(b'\n');
                }
                staged.write_all(&line)?;
                line.clear();
            }
        }
        staged.write_all(entry.json_string().as_bytes())?;
        staged.write_all(b"\n")?;
        staged.as_file().set_permissions(metadata.permissions())?;
        staged.as_file().sync_all()?;
        let published_identity = file_identity_from_metadata(&staged.as_file().metadata()?);
        #[cfg(windows)]
        {
            if windows_branch_safety::link_count(&source)? != 1 {
                return Err(conflict("session journal has multiple hard links"));
            }
            if windows_branch_safety::security_descriptor(&source)?
                != windows_branch_safety::security_descriptor(staged.as_file())?
            {
                return Err(conflict("session journal security would change"));
            }
        }
        drop(source);
        if stat_session_file(path)? != identity {
            return Err(conflict("session journal changed while selecting a branch"));
        }
        // After rename, the caller must keep the files it already restored.
        staged.persist(path).map_err(|error| error.error)?;
        sync_parent_dir(path);
        self.file_identity = Some(published_identity);
        Ok(())
    }

    /// `_hasConversation()`：是否已有 user/assistant 消息。
    ///
    /// 只统计能解析成 typed message 的条目。用于决定是否允许首次落盘：只有 setup 条目
    /// （模型、thinking level、system 提示）的会话留在内存，避免“打开又关闭”留下空文件；
    /// 从 user 消息（而不是首条 assistant 回复）开始保存，保证第一轮即使没有完成，prompt
    /// 也已经落盘。
    pub(super) fn has_conversation(&self) -> bool {
        self.file_entries.iter().any(|stored| match &stored.entry {
            FileEntry::Entry(SessionEntry::Message(message_entry)) => {
                matches!(message_entry.message.role(), "user" | "assistant")
            }
            _ => false,
        })
    }

    /// `_persist(entry)`：写入最近追加的条目（含 `parentId` 省略覆盖）。
    ///
    /// 首次发布以临时文件刷盘后排他发布。后续只追加，文件消失时拒绝重建残缺会话。
    pub(super) fn persist_last_entry(&mut self) -> Result<(), SessionManagerError> {
        self.persist_entries(false)
    }

    /// Establish the durable owner of a Work before writing to its separate ledger.
    /// Visiting an empty session still leaves no file, and memory sessions stay in memory.
    pub fn persist_work_owner(&mut self) -> Result<(), SessionManagerError> {
        if !self.persist || self.flushed {
            return Ok(());
        }
        self.with_refreshed_writer(|manager| {
            if manager.flushed {
                Ok(())
            } else {
                manager.persist_entries(true)
            }
        })
    }

    fn persist_entries(&mut self, work_owner: bool) -> Result<(), SessionManagerError> {
        if !self.persist {
            return Ok(());
        }
        let Some(session_file) = self.session_file.clone() else {
            return Ok(());
        };
        // 调用方（`append_entry`）已经取 lease、持进程内写锁并 refresh；这里只负责写。
        if !self.flushed {
            if !work_owner && !self.has_conversation() {
                return Ok(());
            }
            let parent = Path::new(&session_file).parent().unwrap_or(Path::new("."));
            let mut staged = tempfile::NamedTempFile::new_in(parent)
                .map_err(|error| node_fs_error(error, "open", &session_file))?;
            let mut writer = std::io::BufWriter::new(staged.as_file_mut());
            for file_entry in &self.file_entries {
                writer
                    .write_all(file_entry.json_string().as_bytes())
                    .map_err(|error| node_fs_error(error, "write", &session_file))?;
                writer
                    .write_all(b"\n")
                    .map_err(|error| node_fs_error(error, "write", &session_file))?;
            }
            writer
                .flush()
                .map_err(|error| node_fs_error(error, "write", &session_file))?;
            writer
                .get_ref()
                .sync_all()
                .map_err(|error| node_fs_error(error, "fsync", &session_file))?;
            drop(writer);
            let published_identity = file_identity_from_metadata(&staged.as_file().metadata()?);
            staged
                .persist_noclobber(&session_file)
                .map_err(|error| node_fs_error(error.error, "open", &session_file))?;
            // The new file is now visible. A post-publication error would make
            // append_entry roll back memory for a row already published to disk.
            sync_parent_dir(Path::new(&session_file));
            self.flushed = true;
            self.file_identity = Some(published_identity);
            return Ok(());
        } else {
            let Some(entry) = self.file_entries.last() else {
                return Ok(());
            };
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .append(true)
                .open(&session_file)
                .map_err(|error| node_fs_error(error, "open", &session_file))?;
            let length = file
                .metadata()
                .map_err(|error| node_fs_error(error, "stat", &session_file))?
                .len();
            // 读取路径不再补换行；写入前补，保证本次 append 不粘在最后一行。
            if length > 0 {
                let mut last = [0u8; 1];
                file.seek(SeekFrom::Start(length - 1))
                    .map_err(|error| node_fs_error(error, "read", &session_file))?;
                file.read_exact(&mut last)
                    .map_err(|error| node_fs_error(error, "read", &session_file))?;
                if last[0] != b'\n' {
                    file.write_all(b"\n")
                        .map_err(|error| node_fs_error(error, "write", &session_file))?;
                }
            }
            file.write_all(entry.json_string().as_bytes())
                .map_err(|error| node_fs_error(error, "write", &session_file))?;
            file.write_all(b"\n")
                .map_err(|error| node_fs_error(error, "write", &session_file))?;
            file.sync_all()
                .map_err(|error| node_fs_error(error, "fsync", &session_file))?;
        }
        self.update_file_identity_after_write(&session_file)?;
        Ok(())
    }
}

/// 将 writer lease 错误映射为会话数据层错误。
pub(super) fn lease_error_to_session_error(error: SessionWriterLeaseError) -> SessionManagerError {
    match error {
        SessionWriterLeaseError::Busy { path } => SessionManagerError::SessionBusy { path },
        SessionWriterLeaseError::Io { error, path } => node_fs_error(error, "open", &path),
    }
}

/// 会话文件在磁盘上的身份快照。
///
/// `dev`/`ino` 只有 Unix 有；所有平台记录长度与可用的修改时间。用它发现外部替换/追加/截断，
/// 并在变化时 adopt 外部条目（见 `SessionManager::refresh_file_identity`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SessionFileIdentity {
    /// 路径不存在。
    Absent,
    /// 路径存在；`len` 是最后一次观察/写入后的字节数。
    Present {
        #[cfg(unix)]
        dev: u64,
        #[cfg(unix)]
        ino: u64,
        len: u64,
        modified: Option<SystemTime>,
    },
}

pub(super) fn stat_session_file(
    path: impl AsRef<Path>,
) -> Result<SessionFileIdentity, SessionManagerError> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(file_identity_from_metadata(&metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(SessionFileIdentity::Absent)
        }
        Err(error) => Err(SessionManagerError::Io(error)),
    }
}

fn file_identity_from_metadata(metadata: &std::fs::Metadata) -> SessionFileIdentity {
    SessionFileIdentity::Present {
        #[cfg(unix)]
        dev: metadata.dev(),
        #[cfg(unix)]
        ino: metadata.ino(),
        len: metadata.len(),
        modified: metadata.modified().ok(),
    }
}

/// 同目录原子替换的临时路径：`.<name>.tmp.<random hex>`。
///
/// 不以 `.jsonl` 结尾，会话发现/列表按 `*.jsonl` 扫描时会忽略残留文件。
fn atomic_temp_path(session_file: &Path) -> PathBuf {
    let parent = session_file.parent().unwrap_or_else(|| Path::new("."));
    let mut temp_name = session_temp_prefix(session_file);
    temp_name.push(uuid::Uuid::new_v4().simple().to_string());
    parent.join(temp_name)
}

fn session_temp_prefix(session_file: &Path) -> std::ffi::OsString {
    let mut prefix = std::ffi::OsString::from(".");
    prefix.push(session_file.file_name().unwrap_or_default());
    prefix.push(".tmp.");
    prefix
}

/// 清理同一会话的陈旧临时文件。
///
/// 调用方已持有该会话的 writer lease，因此这些临时文件只可能来自崩溃的旧进程；
/// 删除它们是安全的。失败静默（清理不是正确性前提）。
fn cleanup_stale_session_temps(session_file: &Path) {
    let Some(parent) = session_file.parent() else {
        return;
    };
    let prefix = session_temp_prefix(session_file);
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        if file_name
            .as_encoded_bytes()
            .starts_with(prefix.as_encoded_bytes())
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// rename 后同步父目录，保证目录项落盘（`rename` 本身不是 durable 的）。
#[cfg(unix)]
pub(super) fn sync_parent_dir(path: &Path) {
    if let Some(parent) = path.parent()
        && let Ok(directory) = std::fs::File::open(parent)
    {
        let _ = directory.sync_all();
    }
}

#[cfg(not(unix))]
pub(super) fn sync_parent_dir(_path: &Path) {}

#[cfg(windows)]
mod windows_branch_safety;
