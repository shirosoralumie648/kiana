//! Creates and prunes file backups and publishes atomic session-file rewrites.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::Ordering;

use super::js::now_iso_string;
use super::paths::{path_basename, path_dirname, path_join};
use super::{MAX_SESSION_FILE_BACKUPS, NEXT_SESSION_TEMP_FILE, SessionManagerError};

// ---------------------------------------------------------------------------
// 迁移前备份
// ---------------------------------------------------------------------------

/// 迁移前把原文件复制为同目录的 `<文件名>.bak-<UTC 时间戳>`。
///
/// 时间戳沿用会话文件名的约定（`toISOString()` 的 `:` 与 `.` 换成 `-`），固定宽度，
/// 因此按文件名排序即按时间排序。同名备份已存在时追加 `-1`、`-2` 序号（只选择一个
/// 尚不存在的名字）。复制先写同目录临时文件再 `rename`，不会覆盖已有文件。
///
/// 成功返回备份路径；任何读/写失败都返回 [`SessionManagerError::SessionBackupFailed`]，
/// 调用方必须中止迁移（宁可不迁移也不丢数据）。备份成功后清理超出
/// [`MAX_SESSION_FILE_BACKUPS`] 的最旧备份，清理失败不影响迁移。
pub(super) fn create_session_backup(session_file: &str) -> Result<String, SessionManagerError> {
    let timestamp = now_iso_string().replace([':', '.'], "-");
    create_session_backup_at(session_file, &timestamp)
}

/// [`create_session_backup`] 的实现；`timestamp` 已是文件名安全形式（供测试注入固定值）。
pub(super) fn create_session_backup_at(
    session_file: &str,
    timestamp: &str,
) -> Result<String, SessionManagerError> {
    let dir = path_dirname(session_file);
    let base = format!("{}.bak-{timestamp}", path_basename(session_file));
    let mut backup_path = path_join(&[&dir, &base]);
    let mut sequence = 1usize;
    while Path::new(&backup_path).exists() {
        backup_path = path_join(&[&dir, &format!("{base}-{sequence}")]);
        sequence += 1;
    }

    let bytes =
        std::fs::read(session_file).map_err(|error| SessionManagerError::SessionBackupFailed {
            path: session_file.to_string(),
            reason: error.to_string(),
        })?;
    write_bytes_atomically(&backup_path, &bytes).map_err(|error| {
        SessionManagerError::SessionBackupFailed {
            path: session_file.to_string(),
            reason: error.to_string(),
        }
    })?;
    prune_session_backups(session_file);
    Ok(backup_path)
}

/// 只删除本机制生成的备份（`<文件名>.bak-*`），保留最近 [`MAX_SESSION_FILE_BACKUPS`] 个。
///
/// 时间戳固定宽度，按完整路径排序即按时间先后排序。读取目录或删除失败时静默跳过：
/// 备份已经成功，清理只影响磁盘占用，不应让迁移失败。
fn prune_session_backups(session_file: &str) {
    let dir = path_dirname(session_file);
    let prefix = format!("{}.bak-", path_basename(session_file));
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut backups: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .filter(|entry| entry.path().is_file())
        .map(|entry| entry.path().to_string_lossy().into_owned())
        .collect();
    backups.sort();
    let remove_count = backups.len().saturating_sub(MAX_SESSION_FILE_BACKUPS);
    for path in backups.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
}

/// 同目录临时文件 + `rename` 的原子写盘。
///
/// 临时文件用 `create_new` 打开，失败时尽力删除残留临时文件；`rename` 在 Unix 上覆盖
/// 已存在的目标文件（修复场景），在同一目录内是原子的。
pub(super) fn write_bytes_atomically(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path_dirname(path);
    let temp_name = format!(
        ".{}.tmp-{}-{}",
        path_basename(path),
        std::process::id(),
        NEXT_SESSION_TEMP_FILE.fetch_add(1, Ordering::SeqCst)
    );
    let temp_path = path_join(&[&dir, &temp_name]);
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(bytes)?;
        // rename 不会继承目标文件权限：修复/备份不能放宽原会话的 0600 等限制。
        if let Ok(metadata) = std::fs::metadata(path) {
            std::fs::set_permissions(&temp_path, metadata.permissions())?;
        }
        file.flush()?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp_path, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}
