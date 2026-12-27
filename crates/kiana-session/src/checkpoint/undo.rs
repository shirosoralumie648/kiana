//! Undo a checkpoint restore: verify restored files and write back pre-restore bytes.

use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Read, Write};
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
    if files.is_empty() {
        return Ok(Vec::new());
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
    let mut restored = Vec::new();
    let mut completed = 0;
    while completed < files.len() {
        let result = undo_one_file(&root, &files[completed]);
        match result {
            Ok(()) => {
                restored.push(files[completed].path.clone());
                completed += 1;
            }
            Err(error) => {
                files.drain(..completed);
                return Err(error);
            }
        }
    }
    files.clear();
    Ok(restored)
}

fn undo_one_file(root: &Path, file: &RestoreUndoFile) -> Result<(), CheckpointError> {
    verify_undo_target(root, file)?;
    let absolute = undo_target(root, &file.path)?;
    if let Some(bytes) = &file.previous_bytes {
        if let Some(parent) = absolute.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = temp_path(&absolute);
        write_undo_temp(&temp, bytes, file.previous_mode)?;
        fs::rename(&temp, &absolute)?;
    } else {
        match fs::remove_file(&absolute) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(CheckpointError::Io(error)),
        }
        super::restore::remove_empty_ancestors(root, absolute.parent());
    }
    Ok(())
}

/// Write the temporary file used before renaming it over the undo target.
/// Opening with `O_NOFOLLOW` refuses a symbolic link planted at the temp path.
fn write_undo_temp(path: &Path, bytes: &[u8], mode: Option<u32>) -> Result<(), CheckpointError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    {
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            // Discard special permission bits when recreating a regular project file.
            file.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
    }
    Ok(())
}

/// Resolve an undo target below `root`, refusing any symbolic link in its parent
/// components. The final component is checked separately by `verify_undo_target`.
fn undo_target(root: &Path, relative: &str) -> Result<PathBuf, CheckpointError> {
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

fn read_regular_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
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
