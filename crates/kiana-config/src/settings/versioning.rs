//! 设置文件的格式版本、逐版本内存迁移和磁盘备份回滚。

use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use kiana_core::text::strip_bom;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{
    SettingsStorageError,
    audit::{self, ACTOR_CLI, AuditAction, AuditLock, AuditResult, ConfigAuditEntry},
    layers::ConfigLayerSource,
    migrations::migrate_legacy_fields,
    reject_local_migration_symlink, storage,
};

/// 当前支持的最高设置文件版本。
pub const CURRENT_SETTINGS_VERSION: u64 = 1;

/// 纯内存迁移的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationOutcome {
    Unchanged,
    Migrated { from: u64, to: u64 },
}

/// 设置文件声明了无法迁移的版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VersioningError {
    #[error("settingsVersion must be a non-negative integer")]
    InvalidVersion,
    #[error("settings_version_too_new: found version {found}, supported version {supported}")]
    TooNew { found: u64, supported: u64 },
}

/// 一份设置文件的显式迁移结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub scope: ConfigLayerSource,
    pub path: PathBuf,
    pub outcome: MigrationFileOutcome,
}

/// 文件已迁移，或因版本过新被跳过。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationFileOutcome {
    Migrated { from: u64, to: u64, backup: PathBuf },
    SkippedTooNew { found: u64, supported: u64 },
}

/// 显式迁移设置文件时遇到的错误。
#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("settings migration cancelled")]
    Cancelled,
    #[error("settings migration failed for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: SettingsStorageError,
    },
    #[error("could not parse settings file {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: SettingsStorageError,
    },
    #[error(
        "settings_version_too_new in {path}: found version {found}, supported version {supported}"
    )]
    VersionTooNew {
        path: PathBuf,
        found: u64,
        supported: u64,
    },
    #[error(transparent)]
    ReadOnly(#[from] super::SettingsValueError),
}

impl MigrationError {
    pub(super) fn from_storage(path: &Path, source: SettingsStorageError) -> Self {
        match source.downcast::<Self>() {
            Ok(error) => *error,
            Err(source) => Self::Io {
                path: path.to_path_buf(),
                source,
            },
        }
    }

    pub(super) fn parse(path: &Path, source: impl Into<SettingsStorageError>) -> Self {
        Self::Parse {
            path: path.to_path_buf(),
            source: source.into(),
        }
    }
}

/// 一份版本备份的路径、创建时间与原始字节摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupEntry {
    pub version: u64,
    pub path: PathBuf,
    pub created_at: DateTime<Utc>,
    pub sha256: String,
}

/// 回滚失败的原因。冲突会保留设置文件的当前字节。
#[derive(Debug, thiserror::Error)]
pub enum RollbackError {
    #[error("no matching settings backup")]
    NoBackup {
        requested: Option<u64>,
        available: Vec<u64>,
    },
    #[error(
        "settings changed since migration (expected sha256: {expected}, actual sha256: {actual})",
        expected = .expected.as_deref().unwrap_or("<no matching migration audit record>"),
        actual = .actual.as_deref().unwrap_or("<missing settings file>")
    )]
    Conflict {
        expected: Option<String>,
        actual: Option<String>,
    },
    #[error("settings rollback cancelled")]
    Cancelled,
    #[error("settings restored and audited, but backup cleanup failed: {0}")]
    Retention(#[source] io::Error),
    #[error(transparent)]
    File(#[from] SettingsStorageError),
}

impl From<io::Error> for RollbackError {
    fn from(error: io::Error) -> Self {
        Self::File(error.into())
    }
}

/// 列出设置文件的版本备份，按时间和同毫秒的编号从新到旧排列。
pub fn list_backups(path: &Path) -> Result<Vec<BackupEntry>, SettingsStorageError> {
    let mut entries = Vec::new();
    for backup in storage::find_settings_version_backups(path)? {
        match fs::read(&backup.path) {
            Ok(bytes) => entries.push(backup_entry(backup, &bytes)),
            // 并发迁移或强制回滚可能刚清理掉旧备份。
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(entries)
}

/// 持有设置文件锁，按原始字节恢复指定版本的最新备份，并追加回滚审计。
///
/// 调用方传入该作用域的标准设置路径。若持有已加载的设置管理器，成功后应重载其快照。
pub fn rollback_file(
    path: &Path,
    agent_dir: &Path,
    scope: ConfigLayerSource,
    version: Option<u64>,
    force: bool,
    cancel: &CancellationToken,
) -> Result<BackupEntry, RollbackError> {
    check_rollback_cancelled(cancel)?;
    if !matches!(
        scope,
        ConfigLayerSource::User | ConfigLayerSource::Project | ConfigLayerSource::Local
    ) {
        return Err(
            io::Error::new(io::ErrorKind::InvalidInput, "unsupported settings scope").into(),
        );
    }
    let path = std::path::absolute(path)?;
    // 无匹配备份时无需创建锁目录或读取当前设置，持锁后再确认选择。
    select_backup(&path, version)?;
    let agent_dir = storage::resolve_from_cwd(&agent_dir.to_string_lossy());
    let audit = audit::audit_path(Path::new(&agent_dir));
    if scope == ConfigLayerSource::Local {
        reject_local_migration_symlink(&path)?;
    }
    let follow_symlink = scope == ConfigLayerSource::User;
    check_rollback_cancelled(cancel)?;
    storage::with_lock_atomic_file(&path, follow_symlink, |target, current| {
        check_rollback_cancelled(cancel)?;
        if scope == ConfigLayerSource::Local {
            reject_local_migration_symlink(&path)?;
        }
        let selected = select_backup(&path, version)?;
        let restored = fs::read(&selected.path)?;
        let backup = backup_entry(selected, &restored);
        let actual = current.as_deref().map(settings_bytes_sha256);
        let expected = migration_sha256(&audit, &path, scope, &backup)?;
        if !force && (expected.is_none() || expected != actual) {
            return Err(RollbackError::Conflict { expected, actual });
        }
        if let Ok(audit_target) = fs::canonicalize(&audit)
            && fs::canonicalize(target).is_ok_and(|target| target == audit_target)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "settings and migration audit must use distinct files",
            )
            .into());
        }

        let entry = ConfigAuditEntry::new(
            ACTOR_CLI,
            AuditAction::Migrate,
            Some(scope.as_str().to_owned()),
            AuditResult::Ok,
        );
        let from = current.as_deref().and_then(read_settings_version);
        check_rollback_cancelled(cancel)?;
        let replaced_backup = if let (true, Some(bytes)) = (force, current.as_deref()) {
            // 无法解析的文件也要按原字节保留，审计用 null 表示版本未知。
            Some(storage::backup_settings_version(
                &path,
                from.unwrap_or(0),
                entry.ts.parse().map_err(SettingsStorageError::from)?,
                bytes,
            )?)
        } else {
            None
        };
        let new_hash = audit::format_hash(&backup.sha256);
        let entry = entry
            .with_file(Some(path.display().to_string()))
            .with_hashes(
                actual.as_deref().map(audit::format_hash),
                Some(new_hash.clone()),
            )
            .with_fingerprint(Some(new_hash))
            .with_detail(serde_json::json!({
                "operation": "rollback",
                "fromVersion": from,
                "toVersion": backup.version,
                "backup": backup.path.to_string_lossy(),
                "forced": force,
            }));
        commit_settings_change(
            target,
            current.as_deref(),
            &restored,
            replaced_backup.as_deref(),
            &audit,
            Some(&entry),
            cancel,
        )
        .map_err(|error| {
            if matches!(
                error.downcast_ref::<MigrationError>(),
                Some(MigrationError::Cancelled)
            ) {
                RollbackError::Cancelled
            } else {
                RollbackError::File(error)
            }
        })?;
        if let Some(backup) = replaced_backup {
            storage::retain_settings_version_backups_protecting(&path, Some(&backup))
                .map_err(RollbackError::Retention)?;
        }
        Ok(backup)
    })
}

/// 在设置文件锁内替换字节并追加审计。备份在取消或修改失败后清理，仅在无法恢复原字节时保留。
pub(super) fn commit_settings_change(
    target: &Path,
    current: Option<&[u8]>,
    next: &[u8],
    created_backup: Option<&Path>,
    audit: &Path,
    entry: Option<&ConfigAuditEntry>,
    cancel: &CancellationToken,
) -> Result<(), SettingsStorageError> {
    let check_cancelled = || check_migration_cancelled(cancel).map_err(SettingsStorageError::from);
    // 先取得审计锁，避免设置已替换时还要等待另一次审计写入。
    let locked_entry = match check_cancelled().and_then(|()| {
        entry
            .map(|entry| AuditLock::acquire(audit).map(|lock| (lock, entry)))
            .transpose()
            .map_err(SettingsStorageError::from)
    }) {
        Ok(lock) => lock,
        Err(error) => return Err(discard_backup(created_backup, error)),
    };
    if let Err(error) = check_cancelled()
        .and_then(|()| storage::write_settings_atomic_before_rename(target, next, check_cancelled))
    {
        return Err(discard_backup(created_backup, error));
    }

    let audit_result = check_cancelled().and_then(|()| {
        if let Some((lock, entry)) = &locked_entry {
            lock.append(entry)?;
        }
        Ok(())
    });
    if let Err(error) = audit_result {
        // 取消若发生在重命名之后，释放设置文件锁前须恢复原字节或文件缺失的状态。
        let undo = match current {
            Some(bytes) => storage::write_settings_atomic(target, bytes),
            None => fs::remove_file(target),
        };
        if let Err(undo_error) = undo {
            return Err(io::Error::other(format!(
                "{error}; could not restore previous settings: {undo_error}"
            ))
            .into());
        }
        return Err(discard_backup(created_backup, error));
    }
    Ok(())
}

fn discard_backup(backup: Option<&Path>, error: SettingsStorageError) -> SettingsStorageError {
    if let Some(backup) = backup
        && let Err(cleanup) = fs::remove_file(backup)
        && cleanup.kind() != io::ErrorKind::NotFound
    {
        return io::Error::other(format!(
            "{error}; could not remove unused settings backup {}: {cleanup}",
            backup.display()
        ))
        .into();
    }
    error
}

fn select_backup(
    path: &Path,
    version: Option<u64>,
) -> Result<storage::SettingsVersionBackup, RollbackError> {
    let mut available = Vec::new();
    for backup in storage::find_settings_version_backups(path)? {
        if version.is_none_or(|version| version == backup.version) {
            return Ok(backup);
        }
        available.push(backup.version);
    }
    available.sort_unstable();
    available.dedup();
    Err(RollbackError::NoBackup {
        requested: version,
        available,
    })
}

fn backup_entry(backup: storage::SettingsVersionBackup, bytes: &[u8]) -> BackupEntry {
    BackupEntry {
        version: backup.version,
        path: backup.path,
        created_at: backup.ts.and_utc(),
        sha256: settings_bytes_sha256(bytes),
    }
}

fn migration_sha256(
    audit: &Path,
    path: &Path,
    scope: ConfigLayerSource,
    backup: &BackupEntry,
) -> io::Result<Option<String>> {
    match fs::symlink_metadata(audit) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "migration audit must be a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut expected = None;
    for line in BufReader::new(fs::File::open(audit)?).split(b'\n') {
        let line = line?;
        let Some(record) = std::str::from_utf8(&line)
            .ok()
            .and_then(|line| kiana_json::js_parse::parse(line).ok())
        else {
            continue;
        };
        let field = |key| record.get(key).and_then(Value::as_str);
        let detail = |key| record.get("detail").and_then(|detail| detail.get(key));
        let settings_path = record.get("path").or_else(|| record.get("file"));
        let backup_path = record.get("backup").or_else(|| detail("backup"));
        let before = record
            .get("sha256Before")
            .or_else(|| record.get("oldHash"))
            .and_then(Value::as_str)
            .map(audit::strip_hash_prefix);
        if field("action") == Some("migrate")
            && detail("operation").and_then(Value::as_str) != Some("rollback")
            && field("scope") == Some(scope.as_str())
            && settings_path.and_then(Value::as_str).map(Path::new) == Some(path)
            && backup_path.and_then(Value::as_str).map(Path::new) == Some(backup.path.as_path())
            && before == Some(backup.sha256.as_str())
        {
            expected = record
                .get("sha256After")
                .or_else(|| record.get("newHash"))
                .and_then(Value::as_str)
                .map(audit::strip_hash_prefix)
                .map(str::to_owned);
        }
    }
    Ok(expected)
}

fn check_rollback_cancelled(cancel: &CancellationToken) -> Result<(), RollbackError> {
    check_migration_cancelled(cancel).map_err(|_| RollbackError::Cancelled)
}

pub(super) fn check_migration_cancelled(cancel: &CancellationToken) -> Result<(), MigrationError> {
    if cancel.is_cancelled() {
        return Err(MigrationError::Cancelled);
    }
    Ok(())
}

fn read_settings_version(bytes: &[u8]) -> Option<u64> {
    let value = kiana_json::js_parse::parse(&strip_bom(std::str::from_utf8(bytes).ok()?)).ok()?;
    settings_version(&value).ok()
}

pub(super) fn settings_bytes_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn settings_version(value: &Value) -> Result<u64, VersioningError> {
    let Some(version) = value.get("settingsVersion") else {
        return Ok(0);
    };
    version
        .as_u64()
        .or_else(|| {
            let number = version.as_f64()?;
            // JSON 解析器可能用浮点表示大整数。超出 u64 的版本按其上界报告，仍拒绝改写。
            (number >= 0.0 && number.fract() == 0.0).then_some(number as u64)
        })
        .ok_or(VersioningError::InvalidVersion)
}

pub(super) fn ensure_supported_version(found: u64) -> Result<(), VersioningError> {
    if found > CURRENT_SETTINGS_VERSION {
        return Err(VersioningError::TooNew {
            found,
            supported: CURRENT_SETTINGS_VERSION,
        });
    }
    Ok(())
}

/// 将对象原地迁移到当前版本。非对象、当前版本及出错的输入保持原样。
pub fn migrate_to_current(value: &mut Value) -> Result<MigrationOutcome, VersioningError> {
    if !value.is_object() {
        return Ok(MigrationOutcome::Unchanged);
    }
    let from = settings_version(value)?;
    ensure_supported_version(from)?;
    if from == CURRENT_SETTINGS_VERSION {
        return Ok(MigrationOutcome::Unchanged);
    }
    let object = value.as_object_mut().expect("checked object");
    migrate_legacy_fields(object);
    let mut stamped = Map::new();
    stamped.insert(
        "settingsVersion".to_string(),
        CURRENT_SETTINGS_VERSION.into(),
    );
    stamped.extend(
        std::mem::take(object)
            .into_iter()
            .filter(|(key, value)| key != "settingsVersion" && !value.is_null()),
    );
    *object = stamped;
    Ok(MigrationOutcome::Migrated {
        from,
        to: CURRENT_SETTINGS_VERSION,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_and_cancel_after_version_backup_removes_only_new_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let audit = dir.path().join("audit/config.jsonl");
        let original = br#"{"theme":"dark"}"#;
        let next = br#"{"settingsVersion":1,"theme":"dark"}"#;
        fs::write(&path, original).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let ts = Utc::now();
        let older = storage::backup_settings_version(&path, 0, ts, b"earlier bytes").unwrap();
        let cancel = CancellationToken::new();

        let result = storage::with_lock_atomic_file(&path, false, |target, current| {
            let backup = storage::backup_settings_version(&path, 0, ts, original)?;
            cancel.cancel();
            commit_settings_change(
                target,
                current.as_deref(),
                next,
                Some(&backup),
                &audit,
                None,
                &cancel,
            )
        });

        assert!(matches!(
            MigrationError::from_storage(&path, result.unwrap_err()),
            MigrationError::Cancelled
        ));
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read(&older).unwrap(), b"earlier bytes");
        assert!(!audit.exists());
        assert!(dir.path().join("settings.json.lockfile").is_file());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }
}
