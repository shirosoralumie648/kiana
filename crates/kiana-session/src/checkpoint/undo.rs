//! Undo a checkpoint restore: verify restored files and write back pre-restore bytes.

use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

use super::*;

/// Undo a previous restore: verify every file still matches what restore installed,
/// then write back the pre-restore bytes. Nothing is touched when any check fails.
///
/// Files that were already undone stay removed from `files` when a later file fails,
/// so retrying the undo continues with the remaining entries instead of re-checking
/// files whose restored bytes are gone.
pub fn apply_restore_undo(
    workdir: &Path,
    files: &mut Vec<RestoreUndoFile>,
) -> Result<Vec<String>, CheckpointError> {
    Ok(apply_restore_undo_report(workdir, files)?.restored)
}

/// Restore the last rewind and report any retained originals to the local UI.
pub fn apply_restore_undo_report(
    workdir: &Path,
    files: &mut Vec<RestoreUndoFile>,
) -> Result<RestoreUndoReport, CheckpointError> {
    apply_restore_undo_report_with_sync(workdir, files, |file| file.sync_all())
}

pub(super) fn apply_restore_undo_report_with_sync(
    workdir: &Path,
    files: &mut Vec<RestoreUndoFile>,
    sync_file: impl Fn(&fs::File) -> std::io::Result<()>,
) -> Result<RestoreUndoReport, CheckpointError> {
    if files.is_empty() {
        return Ok(RestoreUndoReport::default());
    }
    let root = canonical_workdir(workdir)?;
    for file in files.iter() {
        if !is_safe_relative(&file.path) {
            return Err(CheckpointError::Metadata(format!(
                "unsafe path in undo: {}",
                file.path
            )));
        }
        verify_undo_target(&root, file)?;
    }
    // Recreate or restore content before removing files created by the rewind.
    // A failed write must not first remove the only surviving half of a move.
    files.sort_by_key(|file| file.previous_bytes.is_none());
    let mut report = RestoreUndoReport::default();
    let mut completed = 0;
    while completed < files.len() {
        let result = undo_one_file_with_sync(&root, &files[completed], |file| sync_file(file));
        match result {
            Ok(result) => {
                if let Some(recovery_path) = result.retained {
                    report.retained_originals.push(RetainedOriginal {
                        path: files[completed].path.clone(),
                        recovery_path,
                    });
                }
                report.restored.push(files[completed].path.clone());
                completed += 1;
                if let Err(error) = result.durability {
                    files.drain(..completed);
                    return Err(recovery_diagnostic(
                        error.into(),
                        &report.retained_originals,
                    ));
                }
            }
            Err(error) => {
                files.drain(..completed);
                return Err(recovery_diagnostic(error, &report.retained_originals));
            }
        }
    }
    files.clear();
    Ok(report)
}

pub(super) fn recovery_diagnostic(
    error: CheckpointError,
    retained: &[RetainedOriginal],
) -> CheckpointError {
    if retained.is_empty() {
        return error;
    }
    let recovered = retained
        .iter()
        .map(|item| format!("{} → {}", item.path, item.recovery_path.display(),))
        .collect::<Vec<_>>()
        .join("、");
    CheckpointError::Metadata(format!("{error}。已保留原文件：{recovered}"))
}

fn undo_one_file_with_sync(
    root: &Path,
    file: &RestoreUndoFile,
    sync_file: impl FnOnce(&fs::File) -> std::io::Result<()>,
) -> Result<guarded::Published, CheckpointError> {
    verify_undo_target(root, file)?;
    let absolute = undo_target(root, &file.path)?;
    if file.previous_bytes.is_some()
        && let Some(parent) = absolute.parent()
    {
        fs::create_dir_all(parent)?;
    }
    let policy = match file.previous_mode {
        Some(mode) => WritePolicy::Exact(mode & 0o7777),
        None => WritePolicy::Mode(AtomicWriteMode::ProjectShared),
    };
    let output = file.previous_bytes.as_deref().map(|bytes| (bytes, policy));
    let retain_in = file
        .retained_original
        .as_deref()
        .and_then(|archive| archive.ancestors().nth(3));
    let result = guarded::publish(
        &absolute,
        file.installed.as_ref(),
        output,
        retain_in,
        sync_file,
    )?;
    if output.is_none() {
        super::restore::remove_empty_ancestors(root, absolute.parent());
    }
    Ok(result)
}

/// Resolve an undo target below `root`, refusing any symbolic link in its parent
/// components. The final component is checked separately by `verify_undo_target`.
pub(super) fn undo_target(root: &Path, relative: &str) -> Result<PathBuf, CheckpointError> {
    let parts: Vec<&OsStr> = Path::new(relative)
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part),
            _ => None,
        })
        .collect();
    let Some((&last, parents)) = parts.split_last() else {
        return Err(CheckpointError::Metadata(format!(
            "unsafe path in undo: {relative}"
        )));
    };
    let mut current = root.to_path_buf();
    let mut missing = false;
    for &part in parents {
        current.push(part);
        if missing {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(undo_symlink(relative));
            }
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Err(CheckpointError::Metadata(format!(
                    "undo parent is not a directory: {relative}"
                )));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => missing = true,
            Err(error) => return Err(CheckpointError::Io(error)),
        }
    }
    current.push(last);
    Ok(current)
}

fn verify_undo_target(root: &Path, file: &RestoreUndoFile) -> Result<(), CheckpointError> {
    let target = undo_target(root, &file.path)?;
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return if file.installed.is_none() {
                Ok(())
            } else {
                Err(undo_changed(file))
            };
        }
        Err(error) => return Err(CheckpointError::Io(error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(undo_symlink(&file.path));
    }
    let Some(revision) = &file.installed else {
        return Err(undo_changed(file));
    };
    if !metadata.is_file()
        || metadata.len() != revision.size
        || !undo_mode_matches(&metadata.permissions(), revision.mode)
    {
        return Err(undo_changed(file));
    }
    match read_regular_file(&target) {
        Ok(Some(bytes)) if sha256_hex(&bytes) == revision.sha256 => Ok(()),
        Ok(_) => Err(undo_changed(file)),
        Err(error) if error.kind() == ErrorKind::InvalidInput => Err(undo_changed(file)),
        Err(error) => {
            #[cfg(unix)]
            {
                if error.raw_os_error() == Some(libc::ELOOP) {
                    return Err(undo_symlink(&file.path));
                }
            }
            Err(CheckpointError::Io(error))
        }
    }
}

pub(super) fn read_regular_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

#[cfg(unix)]
fn undo_mode_matches(permissions: &fs::Permissions, expected: Option<u32>) -> bool {
    use std::os::unix::fs::PermissionsExt;
    expected.is_none_or(|mode| permissions.mode() & 0o7777 == mode)
}

#[cfg(not(unix))]
fn undo_mode_matches(_permissions: &fs::Permissions, _expected: Option<u32>) -> bool {
    true
}

fn undo_changed(file: &RestoreUndoFile) -> CheckpointError {
    CheckpointError::Metadata(format!("file changed since restore: {}", file.path))
}

fn undo_symlink(relative: &str) -> CheckpointError {
    CheckpointError::Metadata(format!(
        "refusing to undo through symbolic link: {relative}"
    ))
}
