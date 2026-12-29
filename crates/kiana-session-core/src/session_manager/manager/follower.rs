//! 只读跟随、接手升级与旧持有者协作降级。

use std::path::Path;
use std::time::Duration;

use crate::session_writer_lease::{SessionWriterLease, bound::BoundSelection};

use super::super::migration::{migrate_stored_to_current_version, stored_session_version};
use super::super::paths::resolve_path_default;
use super::super::{CURRENT_SESSION_VERSION, SessionManagerError, node_fs_error};
use super::SessionManager;
use super::persistence::lease_error_to_session_error;

impl SessionManager {
    /// Open while holding a fresh lease before reading or migrating the file.
    pub fn open_exclusive(
        path: &str,
        session_dir: Option<&str>,
        cwd_override: Option<&str>,
    ) -> Result<Self, SessionManagerError> {
        let resolved = resolve_path_default(path);
        if let Some(parent) = Path::new(&resolved).parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| node_fs_error(error, "mkdir", &parent.to_string_lossy()))?;
        }
        let lease = SessionWriterLease::acquire_for_open(Path::new(&resolved))
            .map_err(lease_error_to_session_error)?;
        let manager = Self::open_with_access(
            &resolved,
            session_dir,
            cwd_override,
            false,
            false,
            Some(lease),
        )?;
        if let Some(lease) = &manager.writer_lease {
            lease.enable_sharing();
        }
        Ok(manager)
    }

    /// 当前是否以只读跟随方式打开。
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// 只读打开时是否发现旧版本文件，接手后需要备份并迁移重写。
    pub fn needs_migration(&self) -> bool {
        self.needs_migration
    }

    /// 只读跟随刷新：文件长度/身份变化时重新加载并重建索引；返回是否有更新。
    ///
    /// 读取路径不取 writer lease，也不写盘；末尾尚未写完的半行会被解析器跳过，
    /// 下一次刷新再完整采纳。
    pub fn adopt_external_entries(&mut self) -> Result<bool, SessionManagerError> {
        if !self.persist {
            return Ok(false);
        }
        let Some(session_file) = self.session_file.clone() else {
            return Ok(false);
        };
        if !Path::new(&session_file).exists() {
            if self.flushed {
                return Err(SessionManagerError::SessionFileMissing { path: session_file });
            }
            return Ok(false);
        }
        self.verify_selection_prefix(&session_file)?;
        let before = self.file_identity.clone();
        if self.read_only && self.selected_snapshot.is_some() {
            // Do not expose entries loaded from a file that fails the second check.
            let mut refreshed = self.clone();
            refreshed.refresh_file_identity()?;
            self.verify_selection_prefix(&session_file)?;
            let previous = self.selected_snapshot.as_ref().expect("checked above");
            let snapshot =
                super::super::SessionFileSnapshot::from_file(&std::fs::File::open(&session_file)?)?;
            let digest = Self::hash_selected_prefix(&session_file, previous, snapshot.len())?;
            Self::verify_selection_snapshot(&session_file, &snapshot)?;
            refreshed.selected_snapshot = Some(snapshot);
            refreshed.selected_digest = Some(digest);
            let changed = refreshed.file_identity != before;
            *self = refreshed;
            return Ok(changed);
        }
        self.refresh_file_identity()?;
        Ok(self.file_identity != before)
    }

    /// 使用旧版租约协议打开并接手；此接口不绑定模型或分支选择。
    ///
    /// 旧版本文件在打开时会迁移重写，因此必须先拿到 lease 再打开，避免迁移撞上
    /// 旧写者；失败时原文件不变。
    pub fn open_with_takeover(
        session_file: &str,
        session_dir: Option<&str>,
        cwd_override: Option<&str>,
        timeout: Duration,
    ) -> Result<Self, SessionManagerError> {
        let lease = SessionWriterLease::try_acquire_takeover(Path::new(session_file), timeout)
            .map_err(lease_error_to_session_error)?;
        let mut manager = Self::open(session_file, session_dir, cwd_override)?;
        manager.acquire_existing_writer_lease()?;
        drop(lease);
        Ok(manager)
    }

    /// 使用旧版租约协议请求写权；此接口不绑定模型或分支选择。
    ///
    /// 先采纳磁盘上最新条目，再对只读期间发现的旧版本文件做备份与迁移重写。
    /// 失败时保持只读并释放刚取得的 lease。
    pub fn upgrade_to_writer(&mut self, timeout: Duration) -> Result<(), SessionManagerError> {
        if !self.persist {
            self.read_only = false;
            return Ok(());
        }
        if self.writer_lease.is_some() && !self.read_only {
            return Ok(());
        }
        let Some(session_file) = self.session_file.clone() else {
            self.read_only = false;
            return Ok(());
        };
        let lease = SessionWriterLease::try_acquire_takeover_with_session(
            Path::new(&session_file),
            &self.session_id,
            timeout,
        )
        .map_err(lease_error_to_session_error)?;
        self.finish_writer_upgrade(lease, None)
    }

    pub(super) fn finish_writer_upgrade(
        &mut self,
        lease: SessionWriterLease,
        expected: Option<&BoundSelection>,
    ) -> Result<(), SessionManagerError> {
        self.writer_lease = Some(lease);
        self.read_only = false;
        let result: Result<(), SessionManagerError> = self.with_refreshed_writer(|manager| {
            manager.verify_current_selection()?;
            if expected.is_some_and(|selection| manager.bound_selection() != *selection) {
                return Err(SessionManagerError::SessionFileConflict {
                    path: manager.session_file.clone().unwrap_or_default(),
                    reason: "bound selection changed after writer release; ownership is uncertain"
                        .into(),
                });
            }
            let header_version = manager
                .file_entries
                .iter()
                .find(|entry| entry.kind() == "session")
                .map(stored_session_version);
            let stale = header_version
                .is_some_and(|version| version < CURRENT_SESSION_VERSION || version.is_nan());
            if manager.needs_migration || stale {
                let _ = migrate_stored_to_current_version(&mut manager.file_entries);
                manager.invalidate_projection();
                manager.backup_before_migration()?;
                manager.rewrite_current_file()?;
                manager.needs_migration = false;
            }
            manager.verify_current_file_identity()?;
            Ok(())
        });
        if result.is_err() {
            self.writer_lease = None;
            self.read_only = true;
        } else {
            self.selected_snapshot = None;
            self.selected_digest = None;
            if let Some(lease) = &self.writer_lease {
                lease.enable_sharing();
            }
        }
        result
    }

    /// 旧持有者协作降级：刷盘后释放 writer lease，切换为只读跟随。
    ///
    /// 已开始的运行可以继续，但之后的追加与审批提交会因只读被拒绝。
    pub fn release_writer_lease(&mut self) {
        if !self.persist {
            self.read_only = true;
            return;
        }
        if let Some(lease) = self.writer_lease.take() {
            {
                let _guard = lease.lock();
                if let Some(session_file) = self.session_file.as_deref()
                    && let Ok(file) = std::fs::OpenOptions::new().read(true).open(session_file)
                {
                    let _ = file.sync_all();
                }
            }
            drop(lease);
        }
        self.read_only = true;
    }

    /// 旧持有者是否看到接手请求（只对持 lease 的写者有意义）。
    pub fn takeover_requested(&self) -> bool {
        self.writer_lease
            .as_ref()
            .is_some_and(SessionWriterLease::takeover_requested)
    }

    /// 确认接手并清除请求标记（新写者接手后调用）。
    pub fn acknowledge_takeover(&self) {
        if let Some(lease) = self.writer_lease.as_ref() {
            lease.acknowledge_takeover();
        }
    }
}
