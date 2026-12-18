//! Commit topics, index, tombstones and audit under the same store lock.

use super::*;

/// 由持有写锁的调用方执行。提交错误时依次尝试恢复全部备份，优先返回回滚中的错误。
/// Audit while the write lease and rollback copies are still held. A returned
/// audit error therefore has the same no-commit semantics as an index error.
pub(in crate::store) fn commit_topics_with_audit<T>(
    paths: &ScopePaths,
    mut changes: BTreeMap<PathBuf, Option<Vec<u8>>>,
    write_index: impl FnOnce() -> MemoryResult<T>,
    audit: impl FnOnce(&T) -> MemoryResult<()>,
) -> MemoryResult<T> {
    let tombstones = changes.remove(&paths.tombstone_path);
    let mut backups = Vec::new();
    let commit = (|| {
        for (path, change) in changes {
            apply_file_change(&path, change.as_deref(), &mut backups)?;
        }
        backups.push((paths.index_path.clone(), file_contents(&paths.index_path)?));
        let index = write_index()?;
        sync_parent(&paths.index_path)?;
        if let Some(tombstones) = tombstones {
            apply_file_change(&paths.tombstone_path, tombstones.as_deref(), &mut backups)?;
        }
        audit(&index)?;
        Ok(index)
    })();
    match commit {
        Ok(index) => Ok(index),
        Err(error) => {
            let mut rollback = Ok(());
            for (path, previous) in backups.into_iter().rev() {
                rollback = write_or_remove(&path, previous.as_deref())
                    .and_then(|changed| if changed { sync_parent(&path) } else { Ok(()) })
                    .and(rollback);
            }
            rollback.and(Err(error))
        }
    }
}

fn file_contents(path: &Path) -> MemoryResult<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(path, error)),
    }
}

fn apply_file_change(
    path: &Path,
    bytes: Option<&[u8]>,
    backups: &mut Vec<(PathBuf, Option<Vec<u8>>)>,
) -> MemoryResult<()> {
    let previous = file_contents(path)?;
    if write_or_remove(path, bytes)? {
        backups.push((path.to_owned(), previous));
        sync_parent(path)?;
    }
    Ok(())
}

fn write_or_remove(path: &Path, bytes: Option<&[u8]>) -> MemoryResult<bool> {
    if let Some(bytes) = bytes {
        return atomic_write(path, bytes).map(|()| true);
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(path, error)),
    }
}
