//! Inspect existing topics without the store's repair or backup paths.
use super::*;
use std::io::Read as _;

pub(super) fn read_topics(
    paths: &ScopePaths,
) -> Result<Vec<(PathBuf, MemoryEntry)>, MemoryAdminError> {
    let mut entries = Vec::new();
    visit_topics(paths, false, |path, entry| entries.push((path, entry)))?;
    entries.sort_by(|(_, left), (_, right)| left.id.cmp(&right.id));
    Ok(entries)
}

/// A disappearing file is a failed inspection when reporting literal
/// matches. Ordinary listings continue to skip concurrently removed topics.
pub(super) fn visit_topics(
    paths: &ScopePaths,
    strict: bool,
    mut visit: impl FnMut(PathBuf, MemoryEntry),
) -> Result<(), MemoryAdminError> {
    let dir = &paths.topics_dir;
    let files = match fs::read_dir(dir) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !strict => return Ok(()),
        Err(error) => return Err(MemoryAdminError::io(dir, error)),
    };
    for file in files {
        let file = file.map_err(|error| MemoryAdminError::io(dir, error))?;
        let path = file.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|id| is_valid_id(id))
        else {
            continue;
        };
        if !file
            .file_type()
            .map_err(|error| MemoryAdminError::io(&path, error))?
            .is_file()
        {
            continue;
        }
        let bytes = match read_topic(&path, paths.scope, id) {
            Ok(bytes) => bytes,
            Err(MemoryAdminError::NotFound { .. }) if !strict => continue,
            Err(error) => return Err(error),
        };
        let entry = parse_topic(&path, id, &bytes)?;
        visit(path, entry);
    }
    Ok(())
}

pub(super) fn read_topic(
    path: &Path,
    scope: MemoryScope,
    id: &str,
) -> Result<Vec<u8>, MemoryAdminError> {
    let map_error = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => MemoryAdminError::NotFound {
            scope,
            id: id.into(),
        },
        _ => MemoryAdminError::io(path, error),
    };
    if !fs::symlink_metadata(path).map_err(map_error)?.is_file() {
        return Err(MemoryAdminError::Io(format!(
            "memory entry is not a regular file at {}",
            path.display()
        )));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(map_error)?;
    if !file.metadata().map_err(map_error)?.is_file() {
        return Err(MemoryAdminError::Io(format!(
            "memory entry is not a regular file at {}",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(map_error)?;
    Ok(bytes)
}

pub(super) fn parse_topic(
    path: &Path,
    id: &str,
    bytes: &[u8],
) -> Result<MemoryEntry, MemoryAdminError> {
    let entry = MemoryEntry::from_file_bytes(bytes).map_err(|_| corrupt(path))?;
    if entry.id != id {
        return Err(corrupt(path));
    }
    Ok(entry)
}
