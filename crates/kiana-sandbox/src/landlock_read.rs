//! Landlock allows path subtrees cumulatively. Build a read allowlist by granting
//! the siblings of each denied branch and descending only where another deny applies.

use std::collections::BTreeSet;
use std::ffi::CString;
use std::fs::{File, read_dir};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::execution_policy::resolve_real_path;

pub(crate) const EXECUTE: u64 = 1 << 0;
pub(crate) const READ_FILE: u64 = 1 << 2;
pub(crate) const READ_DIR: u64 = 1 << 3;
pub(crate) const ACCESS: u64 = EXECUTE | READ_FILE | READ_DIR;

pub(crate) fn allow_read_siblings(
    denied: &[PathBuf],
    credential_files: &[PathBuf],
    mut grant: impl FnMut(&File, u64) -> io::Result<()>,
) -> io::Result<()> {
    let root = Path::new("/");
    let directory = open_at(libc::AT_FDCWD, root.as_os_str())?;
    let mut pending = vec![(directory, root.to_path_buf())];
    while let Some((directory, path)) = pending.pop() {
        if is_denied(&path, denied, credential_files) {
            continue;
        }
        // A file exclusion needs no directory-listing exclusion. Without this
        // separate grant, Git and other tools cannot enumerate a project with .env.
        if !denied.iter().any(|denied| denied.starts_with(&path)) {
            grant(&directory, READ_DIR).map_err(|error| path_error(&path, error))?;
        }
        let entries = match read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd())) {
            Ok(entries) => entries,
            // A protected branch the host cannot list receives no read rules.
            // This also handles daemon directories restricted to root.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && path != root => {
                continue;
            }
            Err(error) => return Err(path_error(&path, error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| path_error(&path, error))?;
            let name = entry.file_name();
            let child = path.join(&name);
            if is_denied(&child, denied, credential_files) {
                continue;
            }
            let handle = match open_at(directory.as_raw_fd(), &name) {
                Ok(handle) => handle,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(path_error(&child, error)),
            };
            let kind = handle
                .metadata()
                .map_err(|error| path_error(&child, error))?
                .file_type();
            if denied
                .iter()
                .chain(credential_files)
                .any(|denied| denied.starts_with(&child))
            {
                if kind.is_dir() {
                    pending.push((handle, child));
                }
            } else if kind.is_dir() {
                grant(&handle, ACCESS).map_err(|error| path_error(&child, error))?;
            } else if kind.is_file() {
                grant(&handle, EXECUTE | READ_FILE).map_err(|error| path_error(&child, error))?;
            }
        }
    }
    Ok(())
}

fn is_denied(path: &Path, denied: &[PathBuf], credentials: &[PathBuf]) -> bool {
    denied
        .iter()
        .chain(credentials)
        .any(|denied| path.starts_with(denied))
}

/// Find existing credential filenames before constructing path-beneath grants.
/// The walker never opens file contents or traverses symlinked directories.
pub(crate) fn credential_file_paths(
    cwd: &Path,
    writable_roots: &[PathBuf],
    launch_home: Option<&Path>,
    denied: &[PathBuf],
) -> io::Result<Vec<PathBuf>> {
    let cwd = resolve_real_path(cwd)?;
    let home = launch_home
        .map(|path| resolve_real_path(&cwd.join(path)))
        .transpose()?;
    let normal_home = std::env::home_dir()
        .map(|path| resolve_real_path(&path))
        .transpose()?;
    let mut roots = writable_roots.to_vec();
    roots.push(cwd);
    let mut credentials = BTreeSet::new();
    if let Some(home) = &normal_home {
        // The host home may contain unrelated projects and large build caches.
        // In addition to the workspace, inspect the home and its configuration directories.
        for directory in [home.clone(), resolve_real_path(&home.join(".cargo"))?] {
            collect_credentials(&directory, false, denied, &mut credentials)?;
        }
        for name in [".config", ".kiana", ".docker"] {
            roots.push(resolve_real_path(&home.join(name))?);
        }
    }
    if let Some(home) = home.filter(|home| Some(home) != normal_home.as_ref()) {
        roots.push(home);
    }
    roots.sort();
    roots.dedup();
    let mut scanned = Vec::<PathBuf>::new();
    for root in roots {
        if scanned.iter().any(|parent| root.starts_with(parent)) {
            continue;
        }
        // Never recurse into the mount table or kernel and device filesystems.
        if root == Path::new("/")
            || ["/proc", "/sys", "/dev"]
                .iter()
                .any(|path| root.starts_with(path))
        {
            continue;
        }
        collect_credentials(&root, true, denied, &mut credentials)?;
        scanned.push(root);
    }
    Ok(credentials.into_iter().collect())
}

fn collect_credentials(
    root: &Path,
    recursive: bool,
    denied: &[PathBuf],
    credentials: &mut BTreeSet<PathBuf>,
) -> io::Result<()> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        if denied.iter().any(|path| directory.starts_with(path)) {
            continue;
        }
        let entries = match read_dir(&directory) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            Err(error) => return Err(path_error(&directory, error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| path_error(&directory, error))?;
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(path_error(&entry.path(), error)),
            };
            if kind.is_dir() {
                if recursive {
                    pending.push(entry.path());
                }
            } else if is_credential_name(entry.file_name().as_bytes()) {
                let path = entry.path();
                let target = if kind.is_symlink() {
                    resolve_real_path(&path)?
                } else {
                    path.clone()
                };
                let metadata = match target.metadata() {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(path_error(&target, error)),
                };
                if metadata.is_file() {
                    // A different directory entry for the same inode cannot be
                    // excluded with a path exception unless its name is known.
                    if metadata.nlink() > 1 {
                        return Err(path_error(
                            &target,
                            io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "cannot protect a hard-linked credential file in Landlock",
                            ),
                        ));
                    }
                    credentials.insert(target);
                }
                credentials.insert(path);
            }
        }
    }
    Ok(())
}

fn is_credential_name(name: &[u8]) -> bool {
    name == b".env" || name.ends_with(b".pem") || name.ends_with(b".key")
}

fn path_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

fn open_at(directory: libc::c_int, name: &std::ffi::OsStr) -> io::Result<File> {
    let name = CString::new(name.as_bytes()).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidInput, "path contains an interior NUL")
    })?;
    // SAFETY: name is NUL-terminated and directory is a live O_PATH directory or AT_FDCWD.
    let fd = unsafe {
        libc::openat(
            directory,
            name.as_ptr(),
            libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor exclusively owned here.
    Ok(unsafe { File::from_raw_fd(fd) })
}
