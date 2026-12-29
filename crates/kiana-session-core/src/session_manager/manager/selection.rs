//! Selection-bound session opening and file identity checks.

use super::super::discovery::session_cwd_matches;
use super::super::paths::resolve_path_default;
use super::super::{SessionManagerError, SessionSelection};
use super::SessionManager;
use super::persistence::lease_error_to_session_error;
use crate::session_writer_lease::SessionWriterLease;
use std::path::Path;

impl SessionManager {
    /// 按列表扫描时的文件身份打开；路径在选择后变化则报冲突。
    pub fn open_selected(
        info: &SessionSelection,
        session_dir: Option<&str>,
        read_only: bool,
    ) -> Result<Self, SessionManagerError> {
        if read_only {
            return Self::open_selected_with_lease(info, session_dir, None);
        }
        let lease = SessionWriterLease::acquire_fresh_for_session(
            Path::new(&info.path),
            Some(&info.id),
            false,
        )
        .map_err(lease_error_to_session_error)?;
        Self::open_selected_with_lease(info, session_dir, Some(lease))
    }

    /// 以选中的文件快照创建副本，避免重新按路径读取替换文件。
    pub fn fork_selected(
        info: &SessionSelection,
        target_cwd: &str,
        session_dir: Option<&str>,
    ) -> Result<Self, SessionManagerError> {
        let source = Self::open_selected(info, session_dir, true)?;
        Self::fork_from_entries(
            resolve_path_default(&info.path),
            resolve_path_default(target_cwd),
            source.file_entries,
            session_dir,
            None,
        )
    }

    /// 等待原窗口释放写权后，核对列表选择的身份并打开。
    pub fn open_selected_with_takeover(
        info: &SessionSelection,
        session_dir: Option<&str>,
        timeout: std::time::Duration,
    ) -> Result<Self, SessionManagerError> {
        let lease = SessionWriterLease::try_acquire_takeover_with_session(
            Path::new(&info.path),
            &info.id,
            timeout,
        )
        .map_err(lease_error_to_session_error)?;
        Self::open_selected_with_lease(info, session_dir, Some(lease))
    }

    fn open_selected_with_lease(
        info: &SessionSelection,
        session_dir: Option<&str>,
        lease: Option<SessionWriterLease>,
    ) -> Result<Self, SessionManagerError> {
        let _guard = lease.as_ref().map(SessionWriterLease::lock);
        let snapshot = &info.snapshot;
        info.verify_sample()?;
        // Read-only loading performs old-format migration only in memory.  If we own the
        // lease, publish that migration below under the same lock, without re-locking.
        let mut manager = Self::open_with_access(&info.path, session_dir, None, true, true, None)?;
        info.verify_sample()?;
        if manager.session_id != info.id
            || !session_cwd_matches(Some(&manager.cwd), &resolve_path_default(&info.cwd))
        {
            return Err(SessionManagerError::SessionFileConflict {
                path: info.path.clone(),
                reason: "selected session identity changed".to_string(),
            });
        }
        manager.selected_snapshot = Some(snapshot.clone());
        manager.selected_digest = Some(Self::hash_selected_prefix(
            &info.path,
            snapshot,
            snapshot.len(),
        )?);
        // The manager was loaded before hashing; ensure the selected view did not
        // change during that load before exposing it or migrating it.
        info.verify_sample()?;
        if let Some(lease) = lease.as_ref() {
            manager.writer_lease = Some(lease.clone());
            manager.read_only = false;
            if manager.needs_migration {
                Self::verify_selection_snapshot(&info.path, snapshot)?;
                manager.backup_before_migration()?;
                manager.rewrite_current_file()?;
                manager.verify_current_file_identity()?;
                manager.needs_migration = false;
            }
            manager.selected_snapshot = None;
            manager.selected_digest = None;
            lease.enable_sharing();
        }
        Ok(manager)
    }

    /// Hash one selected file, with stable identity and metadata across the read.
    pub(super) fn hash_selected_prefix(
        path: &str,
        expected: &super::super::SessionFileSnapshot,
        len: u64,
    ) -> Result<[u8; 32], SessionManagerError> {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut file = std::fs::File::open(path)?;
        let before = super::super::SessionFileSnapshot::from_file(&file)?;
        if !before.same_file_as(expected) || before.len() < len {
            return Err(SessionManagerError::SessionFileConflict {
                path: path.to_string(),
                reason: "selected file was replaced or truncated".to_string(),
            });
        }
        let mut hash = Sha256::new();
        let mut remaining = len;
        let mut buffer = [0_u8; 8192];
        while remaining > 0 {
            let limit = (remaining as usize).min(buffer.len());
            let count = file.read(&mut buffer[..limit])?;
            if count == 0 {
                return Err(SessionManagerError::SessionFileConflict {
                    path: path.to_string(),
                    reason: "selected file was truncated".to_string(),
                });
            }
            hash.update(&buffer[..count]);
            remaining -= count as u64;
        }
        if super::super::SessionFileSnapshot::from_file(&file)? != before
            || super::super::SessionFileSnapshot::from_file(&std::fs::File::open(path)?)? != before
        {
            return Err(SessionManagerError::SessionFileConflict {
                path: path.to_string(),
                reason: "selected file changed while reading".to_string(),
            });
        }
        Ok(hash.finalize().into())
    }

    /// 在同一进程内串行化磁盘采纳、写入校验和实际写入。
    pub(crate) fn with_refreshed_writer<T, E>(
        &mut self,
        write: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<SessionManagerError>,
    {
        self.ensure_writer_lease()?;
        let lease = self.writer_lease.clone();
        let _guard = lease.as_ref().map(SessionWriterLease::lock);
        self.verify_current_selection()?;
        self.refresh_file_identity()?;
        write(self)
    }

    pub(super) fn verify_current_file_identity(&self) -> Result<(), SessionManagerError> {
        if let Some(path) = &self.session_file {
            if let Some(snapshot) = &self.selected_snapshot {
                Self::verify_selection_snapshot(path, snapshot)?;
            }
            if self.file_identity.as_ref() != Some(&super::persistence::stat_session_file(path)?) {
                return Err(SessionManagerError::SessionFileConflict {
                    path: path.clone(),
                    reason: "file changed during open or migration".to_string(),
                });
            }
        }
        Ok(())
    }

    pub(super) fn verify_current_selection(&self) -> Result<(), SessionManagerError> {
        if let Some(path) = &self.session_file {
            self.verify_selection_prefix(path)?;
        }
        Ok(())
    }

    pub(super) fn verify_selection_prefix(&self, path: &str) -> Result<(), SessionManagerError> {
        if let (Some(snapshot), Some(expected)) = (&self.selected_snapshot, self.selected_digest) {
            if Self::hash_selected_prefix(path, snapshot, snapshot.len())? != expected {
                return Err(SessionManagerError::SessionFileConflict {
                    path: path.to_string(),
                    reason: "selected file prefix changed".to_string(),
                });
            }
        }
        Ok(())
    }

    pub(super) fn verify_selection_snapshot(
        path: &str,
        expected: &super::super::SessionFileSnapshot,
    ) -> Result<(), SessionManagerError> {
        let file = std::fs::File::open(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                SessionManagerError::SessionFileMissing {
                    path: path.to_string(),
                }
            } else {
                SessionManagerError::Io(error)
            }
        })?;
        if super::super::SessionFileSnapshot::from_file(&file)? != *expected {
            return Err(SessionManagerError::SessionFileConflict {
                path: path.to_string(),
                reason: "selected file changed".to_string(),
            });
        }
        Ok(())
    }
}
