//! 保存迁移前的源数据和备份清单，为恢复提供可核对的输入。

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{AdoptionReceipt, DurableWorkLedgerV3, MANIFEST_FILE, MigrationError, canonical};
use crate::work_d0::Digest;

const SOURCE_FILE: &str = "work-ledger-v2.json";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackupManifest {
    pub(super) slot: String,
    migration_id: String,
    source_fingerprint: Digest,
}

pub(super) fn backup_manifest(
    store: &DurableWorkLedgerV3,
    receipt: &AdoptionReceipt,
) -> BackupManifest {
    backup_manifest_at(store.slot(), receipt)
}

/// 阻塞线程池任务 panic/取消时的统一错误包装（`JoinError` 不是 `io::Error`）。
pub(super) fn join_error(error: tokio::task::JoinError) -> MigrationError {
    MigrationError::Io(io::Error::other(format!(
        "migration blocking task failed: {error}"
    )))
}

pub(super) fn backup_manifest_at(slot: &str, receipt: &AdoptionReceipt) -> BackupManifest {
    BackupManifest {
        slot: slot.to_owned(),
        migration_id: receipt.migration_id.clone(),
        source_fingerprint: receipt.source_fingerprint.clone(),
    }
}

/// 旧签名薄转发：保留给同步调用方；异步路径用 [`write_backup_at`] 把参数搬进
/// `spawn_blocking`（`&DurableWorkLedgerV3` 不能跨线程借用）。
#[expect(
    dead_code,
    reason = "retain the store-taking forwarding form for sync callers"
)]
pub(super) fn write_backup(
    store: &DurableWorkLedgerV3,
    dir: &Path,
    receipt: &AdoptionReceipt,
    source: &str,
) -> Result<(), MigrationError> {
    write_backup_at(
        store.slot(),
        store.storage_path().as_deref(),
        dir,
        receipt,
        source,
    )
}

/// 写备份的核心实现：只依赖拥有的 slot 与存储路径，便于整体放进阻塞线程池。
pub(super) fn write_backup_at(
    slot: &str,
    storage_path: Option<&Path>,
    dir: &Path,
    receipt: &AdoptionReceipt,
    source: &str,
) -> Result<(), MigrationError> {
    if let Some(slot) = storage_path
        && let Some(ancestor) = dir.ancestors().find(|path| path.is_dir())
        && ancestor.canonicalize()?.starts_with(slot.canonicalize()?)
    {
        return Err(MigrationError::BackupMismatch(
            "backup is inside the live work slot".into(),
        ));
    }
    fs::create_dir_all(dir)?;
    let manifest = backup_manifest_at(slot, receipt);
    persist_backup_file(dir, SOURCE_FILE, source.as_bytes())?;
    persist_backup_file(dir, MANIFEST_FILE, canonical(&manifest)?.as_bytes())?;
    let (verified, bytes) = read_backup(dir)?;
    if verified != manifest || bytes != source.as_bytes() {
        return Err(MigrationError::BackupMismatch(
            "backup differs from frozen source".into(),
        ));
    }
    sync_directory(dir)?;
    if let Some(parent) = dir.canonicalize()?.parent() {
        sync_directory(parent)?;
    }
    Ok(())
}

fn persist_backup_file(dir: &Path, name: &str, contents: &[u8]) -> Result<(), MigrationError> {
    let path = dir.join(name);
    if !path.exists() {
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(contents)?;
        temp.as_file().sync_all()?;
        if let Err(error) = temp.persist_noclobber(&path)
            && error.error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error.error.into());
        }
    }
    if !fs::symlink_metadata(&path)?.is_file() || fs::read(&path)? != contents {
        return Err(MigrationError::BackupMismatch(format!(
            "backup file {name} differs"
        )));
    }
    Ok(())
}

pub(super) fn read_backup(dir: &Path) -> Result<(BackupManifest, Vec<u8>), MigrationError> {
    let manifest: BackupManifest = read_backup_json(&fs::read(dir.join(MANIFEST_FILE))?)?;
    let bytes = fs::read(dir.join(SOURCE_FILE))?;
    if Digest::from_bytes(&bytes) != manifest.source_fingerprint {
        return Err(MigrationError::BackupMismatch(
            "source SHA-256 differs".into(),
        ));
    }
    Ok((manifest, bytes))
}

pub(super) fn read_backup_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, MigrationError> {
    serde_json::from_slice(bytes).map_err(|error| MigrationError::BackupMismatch(error.to_string()))
}

pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
