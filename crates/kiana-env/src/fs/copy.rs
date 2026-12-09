use super::Outcome;
use crate::{errors::Failure, sys};
use ignore::WalkBuilder;
use serde_json::{Value, json};
use std::fs::{self, FileType};
use std::io;
use std::path::{Path, PathBuf};

/// Stage a copy on the destination filesystem, then publish it as a single rename.
pub fn copy(
    source: &str,
    destination: &str,
    recursive: bool,
    overwrite: bool,
    aborted: &dyn Fn() -> bool,
) -> Outcome<Value> {
    copy_path(
        Path::new(source),
        Path::new(destination),
        recursive,
        overwrite,
        aborted,
    )
    .map(|()| json!({}))
    .map_err(|error| Failure::io_between(&error, "copy", source, Some(destination)))
}

fn copy_path(
    source: &Path,
    destination: &Path,
    recursive: bool,
    overwrite: bool,
    aborted: &dyn Fn() -> bool,
) -> io::Result<()> {
    check_cancel(aborted)?;
    let source_type = fs::symlink_metadata(source)?.file_type();
    let name = destination
        .file_name()
        .ok_or_else(|| sys::synthetic("EINVAL"))?;
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let destination = parent.join(name);
    if source_type.is_dir() {
        if !recursive {
            return Err(sys::synthetic("EISDIR"));
        }
        let absolute_source = source.canonicalize()?;
        if destination.starts_with(absolute_source) {
            return Err(sys::synthetic("EINVAL"));
        }
    }
    // Directories are never merged or replaced. A regular file or link can replace an
    // existing file or link, with its new contents becoming visible all at once.
    let replace = overwrite && !source_type.is_dir();
    match fs::symlink_metadata(&destination) {
        Ok(metadata) if replace && (metadata.is_file() || metadata.is_symlink()) => {
            if !source_type.is_symlink()
                && !metadata.is_symlink()
                && source.canonicalize()? == destination.canonicalize()?
            {
                return Err(sys::synthetic("EINVAL"));
            }
        }
        Ok(_) => return Err(sys::synthetic("EEXIST")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let staging = StagingDirectory(PathBuf::from(sys::mkdtemp(
        &parent.join(".kiana-copy-").to_string_lossy(),
    )?));
    let staged_path = staging.0.join("entry");
    if source_type.is_dir() {
        copy_tree(source, &staged_path, aborted)?;
    } else {
        copy_entry(source, &staged_path, source_type)?;
    }
    check_cancel(aborted)?;
    if replace {
        fs::rename(staged_path, destination)
    } else {
        rename_new(&staged_path, &destination)
    }
}

struct StagingDirectory(PathBuf);

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_cancel(aborted: &dyn Fn() -> bool) -> io::Result<()> {
    if aborted() {
        return Err(sys::synthetic("aborted"));
    }
    Ok(())
}

fn copy_tree(source: &Path, destination: &Path, aborted: &dyn Fn() -> bool) -> io::Result<()> {
    let entries = WalkBuilder::new(source)
        .standard_filters(false)
        .follow_links(false)
        .build();
    for entry in entries {
        check_cancel(aborted)?;
        let entry = entry.map_err(|error| {
            let message = error.to_string();
            error
                .into_io_error()
                .unwrap_or_else(|| io::Error::other(message))
        })?;
        let path = entry.path();
        let relative = path
            .strip_prefix(source)
            .map_err(|_| sys::synthetic("EINVAL"))?;
        let file_type = entry.file_type().ok_or_else(|| sys::synthetic("EIO"))?;
        copy_entry(path, &destination.join(relative), file_type)?;
    }
    Ok(())
}

fn copy_entry(source: &Path, destination: &Path, file_type: FileType) -> io::Result<()> {
    if file_type.is_dir() {
        fs::create_dir(destination)
    } else if file_type.is_symlink() {
        copy_link(&fs::read_link(source)?, destination, file_type)
    } else if file_type.is_file() {
        fs::copy(source, destination).map(drop)
    } else {
        Err(sys::synthetic("ENOTSUP"))
    }
}

#[cfg(unix)]
fn copy_link(target: &Path, destination: &Path, _file_type: FileType) -> io::Result<()> {
    std::os::unix::fs::symlink(target, destination)
}

#[cfg(windows)]
fn copy_link(target: &Path, destination: &Path, file_type: FileType) -> io::Result<()> {
    use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};

    if file_type.is_symlink_dir() {
        symlink_dir(target, destination)
    } else {
        symlink_file(target, destination)
    }
}

#[cfg(unix)]
fn rename_new(source: &Path, destination: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let source = CString::new(source.as_os_str().as_bytes())?;
    let destination = CString::new(destination.as_os_str().as_bytes())?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: both paths are NUL-terminated and live until the system call returns.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    // SAFETY: both paths are NUL-terminated and live until the system call returns.
    let result =
        unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn rename_new(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
    let source = wide(source);
    let destination = wide(destination);
    // SAFETY: Both paths are NUL-terminated and live until the system call returns.
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
