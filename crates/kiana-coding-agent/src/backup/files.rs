//! Keep file selection explicit. Never follow a link while collecting
//! deliverables or publish an incomplete file into a session directory.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

fn invalid() -> io::Error {
    io::Error::other("unsafe backup file")
}

pub(super) fn read(path: &Path, max: u64, private: bool) -> io::Result<Vec<u8>> {
    let mut opts = File::options();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid());
    }
    bounded(opts.open(path)?, max, private)
}

fn bounded(file: File, max: u64, private: bool) -> io::Result<Vec<u8>> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > max {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || (private && meta.mode() & 0o077 != 0) {
            return Err(invalid());
        }
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(invalid());
    }
    Ok(bytes)
}

pub(super) fn relative(root: &Path, path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let segments = path
        .components()
        .map(|c| match c {
            Component::Normal(s) => Ok(s),
            _ => Err(invalid()),
        })
        .collect::<io::Result<Vec<_>>>()?;
    let (file, dirs) = segments.split_last().ok_or_else(invalid)?;
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open, openat};
        let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::RDONLY;
        let mut fd = open(root, flags | OFlags::DIRECTORY, Mode::empty())?;
        for dir in dirs {
            fd = openat(&fd, *dir, flags | OFlags::DIRECTORY, Mode::empty())?;
        }
        bounded(
            openat(&fd, *file, flags | OFlags::NONBLOCK, Mode::empty())?.into(),
            max,
            false,
        )
    }
    #[cfg(not(unix))]
    {
        let mut full = root.to_owned();
        for dir in dirs {
            full.push(dir);
            if !fs::symlink_metadata(&full)?.is_dir() {
                return Err(invalid());
            }
        }
        read(&full.join(file), max, false)
    }
}

/// Destination subdirectories must be real directories even when another
/// process has previously created them. The leaf is never overwritten.
pub(super) fn child(root: &Path, component: &str) -> io::Result<PathBuf> {
    if !safe_name(component) {
        return Err(invalid());
    }
    let path = root.join(component);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if let Err(e) = builder.create(&path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    if !fs::symlink_metadata(&path)?.is_dir() {
        return Err(invalid());
    }
    Ok(path)
}

pub(super) fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.ends_with([' ', '.'])
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && !matches!(
            name.split('.')
                .next()
                .unwrap_or("")
                .to_ascii_uppercase()
                .as_str(),
            "PRN"
                | "AUX"
                | "NUL"
                | "CON"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
}

pub(super) fn write_new(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Ok(m) if m.is_dir() => {}
        _ => return Err(invalid()),
    }
    let mut rows = Vec::new();
    for e in fs::read_dir(dir)? {
        let entry = e?;
        if !entry.file_type()?.is_symlink() {
            rows.push(entry.path());
        }
    }
    rows.sort();
    Ok(rows)
}
