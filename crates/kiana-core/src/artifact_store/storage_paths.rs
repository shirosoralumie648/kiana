use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::file_lock::FileLock;

use super::{ArtifactError, io_error};

pub(super) const STORE_MARKER: &str = ".artifact-store";
const LOCK_NAME: &str = ".artifact-gc.lock";
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn path_metadata(path: &Path) -> Result<Option<Metadata>, ArtifactError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

pub(super) fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

pub(super) fn canonical_base(base: &Path) -> Result<Option<PathBuf>, ArtifactError> {
    let base = if base.as_os_str().is_empty() {
        Path::new(".")
    } else {
        base
    };
    match fs::canonicalize(base) {
        Ok(path) if path.is_dir() => Ok(Some(path)),
        Ok(_) => Err(io_error(io::ErrorKind::NotADirectory.into())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

pub(super) fn base_lock(
    base: &Path,
    create: bool,
) -> Result<Option<(PathBuf, FileLock)>, ArtifactError> {
    if create {
        fs::create_dir_all(base).map_err(io_error)?;
    }
    let Some(base) = canonical_base(base)? else {
        return Ok(None);
    };
    let lock = ensure_within(&base, &base.join(LOCK_NAME))?;
    if path_metadata(&lock)?.is_some_and(|metadata| !metadata.is_file()) {
        return Err(io_error(io::ErrorKind::InvalidInput.into()));
    }
    let guard = FileLock::acquire_with_timeout(lock, LOCK_TIMEOUT).map_err(io_error)?;
    Ok(Some((base, guard)))
}

pub(super) fn session_directory(
    base: &Path,
    candidate: &Path,
) -> Result<Option<PathBuf>, ArtifactError> {
    let path = ensure_within(base, candidate)?;
    match path_metadata(&path)? {
        Some(metadata) if metadata.is_dir() => Ok(Some(path)),
        Some(_) => Err(io_error(io::ErrorKind::NotADirectory.into())),
        None => Ok(None),
    }
}

/// Accept a normal child of a verified canonical directory. A child can be
/// missing (for writes). A dangling link is still an existing directory entry.
pub(super) fn ensure_within(root: &Path, candidate: &Path) -> Result<PathBuf, ArtifactError> {
    let invalid = || {
        ArtifactError::PathTraversal(format!(
            "{} is not a direct, non-link child of {}",
            candidate.display(),
            root.display()
        ))
    };
    if candidate.parent() != Some(root) || fs::canonicalize(root).map_err(io_error)? != root {
        return Err(invalid());
    }
    let Some(metadata) = path_metadata(candidate)? else {
        return Ok(candidate.to_path_buf());
    };
    if is_link(&metadata) {
        return Err(invalid());
    }
    let resolved = fs::canonicalize(candidate).map_err(io_error)?;
    if resolved.parent() != Some(root) {
        return Err(invalid());
    }
    Ok(resolved)
}

pub(super) fn open_artifact(path: &Path) -> Result<File, ArtifactError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(io_error)?;
    let metadata = file.metadata().map_err(io_error)?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(ArtifactError::NotFound(path.display().to_string()));
    }
    Ok(file)
}
