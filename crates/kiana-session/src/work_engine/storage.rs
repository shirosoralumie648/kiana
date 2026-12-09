//! Filesystem paths, writer locks, and durable records shared by Work operations.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub(crate) fn load<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    serde_json::from_reader(open_regular(path)?).map_err(io::Error::other)
}

pub(crate) fn save(path: &Path, document: &impl Serialize) -> io::Result<()> {
    let value = serde_json::to_value(document).map_err(io::Error::other)?;
    let bytes = kiana_json::stringify_native(&value);
    write_atomic(path, bytes.as_bytes(), AtomicWriteMode::Private)
}

pub(crate) fn try_lease(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()?;
    Ok(file)
}

pub(super) fn list(directory: &Path, extension: &str) -> io::Result<Vec<String>> {
    let entries = match directory.read_dir() {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && let Some(name) = entry.file_name().to_str()
            && let Some(id) = name.strip_suffix(extension)
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort_unstable();
    Ok(ids)
}

pub(super) fn read_text(path: &Path, limit: u64) -> io::Result<String> {
    let mut text = String::new();
    open_regular(path)?
        .take(limit + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > limit || text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid or oversized workflow file",
        ));
    }
    Ok(text)
}

fn open_regular(path: &Path) -> io::Result<File> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "path must be a regular file");
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid());
    }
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
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    Ok(file)
}
