#[cfg(unix)]
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{MemoryResult, io_error};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 备份现有文件为 `<path>.bak`；失败返回 `None`。
pub(crate) fn backup_file(path: &Path) -> Option<PathBuf> {
    let bytes = fs::read(path).ok()?;
    let mut backup = path.as_os_str().to_owned();
    backup.push(".bak");
    let backup = PathBuf::from(backup);
    atomic_write(&backup, &bytes).ok().map(|()| backup)
}

/// temp+rename 原子写。
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> MemoryResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
    }
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("memory");
    let temp = path.with_file_name(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        counter
    ));
    let result = (|| -> MemoryResult<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|error| io_error(&temp, error))?;
        file.write_all(bytes)
            .map_err(|error| io_error(&temp, error))?;
        file.sync_all().map_err(|error| io_error(&temp, error))?;
        drop(file);
        fs::rename(&temp, path).map_err(|error| io_error(path, error))?;
        #[cfg(unix)]
        {
            if let Some(parent) = path.parent()
                && let Ok(dir) = File::open(parent)
            {
                let _ = dir.sync_all();
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Synchronize the directory entry after a batch changes or deletes a file.
#[cfg(unix)]
pub(super) fn sync_parent(path: &Path) -> MemoryResult<()> {
    if let Some(parent) = path.parent() {
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|error| io_error(parent, error))?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn sync_parent(_path: &Path) -> MemoryResult<()> {
    Ok(())
}
