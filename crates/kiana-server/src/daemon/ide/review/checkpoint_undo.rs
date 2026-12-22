//! Reinstalls pre-checkpoint bytes only where the exact restored file still exists.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use kiana_session::checkpoint::RestoreUndoFile;
use sha2::{Digest, Sha256};

use crate::event_feed::EventFeed;

use super::super::{IdeError, Space, files, paths};
use super::write::{create, stale};

pub(super) fn apply(
    space: &Space,
    entries: &mut Vec<RestoreUndoFile>,
    feed: &EventFeed,
) -> Result<(), IdeError> {
    // Fail before any write if a file was edited during the review.
    for item in entries.iter() {
        let (_directory, entry) = locate(space, item)?;
        verify(&entry, item)?;
    }
    while let Some(item) = entries.last() {
        let (directory, entry) = locate(space, item)?;
        let current = verify(&entry, item)?;
        let etag = install(&directory, &entry, item, current.as_deref())?;
        let path = files::file_path(&item.path)?;
        let operation = if etag.is_some() { "write" } else { "delete" };
        files::publish(feed, space, operation, &path, None, etag.as_deref());
        entries.pop();
    }
    Ok(())
}

fn locate(
    space: &Space,
    item: &RestoreUndoFile,
) -> Result<(paths::Directory, std::path::PathBuf), IdeError> {
    let path = files::file_path(&item.path)?;
    paths::Directory::entry(&space.root.join(path))
}

fn verify(target: &Path, item: &RestoreUndoFile) -> Result<Option<String>, IdeError> {
    match (&item.installed, target.symlink_metadata()) {
        (None, Err(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        (Some(revision), Ok(meta)) if meta.is_file() => {
            let disk = files::DiskFile::read(target)?;
            if meta.len() != revision.size || !same_mode(&meta.permissions(), revision.mode) {
                return Err(stale());
            }
            let exact = if let Some(digest) = disk.etag.strip_prefix("sha256:") {
                digest == revision.sha256
            } else {
                let mut source = files::open_regular(target)?.take(revision.size + 1);
                let mut hash = Sha256::new();
                let mut buffer = [0; 32 * 1024];
                loop {
                    let count = source.read(&mut buffer)?;
                    if count == 0 {
                        break;
                    }
                    hash.update(&buffer[..count]);
                }
                source.limit() == 1
                    && hex::encode(hash.finalize()) == revision.sha256
                    && files::DiskFile::read(target)?.etag == disk.etag
            };
            if !exact {
                return Err(stale());
            }
            Ok(Some(disk.etag))
        }
        _ => Err(stale()),
    }
}

fn install(
    directory: &paths::Directory,
    target: &Path,
    item: &RestoreUndoFile,
    expected_etag: Option<&str>,
) -> Result<Option<String>, IdeError> {
    let Some(bytes) = &item.previous_bytes else {
        fs::remove_file(target)?;
        return Ok(None);
    };
    let permissions = permissions(item.previous_mode);
    if let Some(expected_etag) = expected_etag {
        files::replace_file_with_mode(directory, target, bytes, expected_etag, permissions)?;
    } else {
        create(directory, target, bytes, permissions.as_ref())?;
    }
    Ok(Some(files::etag(bytes)))
}

#[cfg(unix)]
fn permissions(mode: Option<u32>) -> Option<fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;
    // Discard special permission bits when recreating a regular project file.
    mode.map(|mode| fs::Permissions::from_mode(mode & 0o777))
}

#[cfg(not(unix))]
fn permissions(_mode: Option<u32>) -> Option<fs::Permissions> {
    None
}

#[cfg(unix)]
fn same_mode(permissions: &fs::Permissions, expected: Option<u32>) -> bool {
    use std::os::unix::fs::PermissionsExt;
    expected.is_none_or(|mode| permissions.mode() & 0o7777 == mode)
}

#[cfg(not(unix))]
fn same_mode(_permissions: &fs::Permissions, _expected: Option<u32>) -> bool {
    true
}
