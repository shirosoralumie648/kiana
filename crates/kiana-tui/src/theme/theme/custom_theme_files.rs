use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use crate::theme::theme_schema::ThemeError;

pub(super) fn theme_not_found(name: &str) -> ThemeError {
    ThemeError::new(format!("Theme not found: {name}"))
}

pub(super) fn validate_theme_name(name: &str) -> Result<(), ThemeError> {
    let mut components = Path::new(name).components();
    // A colon also introduces drive-relative paths and NTFS streams on Windows.
    if name.contains(['/', '\\', '\0', ':'])
        || name.contains("..")
        || !matches!(components.next(), Some(Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(theme_not_found(name));
    }
    Ok(())
}

pub(super) fn read_custom_theme(dir: &Path, name: &str) -> Result<String, ThemeError> {
    validate_theme_name(name)?;
    CustomThemeDir::resolve(dir)
        .map_err(|_| theme_not_found(name))?
        .read(name)
}

/// A canonical location that is reused when a theme watcher reloads a file.
pub(super) struct CustomThemeDir(PathBuf);

impl CustomThemeDir {
    pub(super) fn resolve(dir: &Path) -> io::Result<Self> {
        dir.canonicalize().map(Self)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    pub(super) fn theme_path(&self, name: &str) -> Result<PathBuf, ThemeError> {
        validate_theme_name(name)?;
        Ok(self.0.join(format!("{name}.json")))
    }

    pub(super) fn open(&self, name: &str) -> Result<File, ThemeError> {
        let candidate = self.theme_path(name)?;
        open_contained_file(&self.0, &candidate).map_err(|_| theme_not_found(name))
    }

    pub(super) fn read(&self, name: &str) -> Result<String, ThemeError> {
        let mut file = self.open(name)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|_| theme_not_found(name))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

fn open_contained_file(root: &Path, candidate: &Path) -> io::Result<File> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let target = candidate.canonicalize()?;
    if !target.starts_with(root) || !target.metadata()?.is_file() {
        return Err(invalid());
    }

    let file = File::open(&target)?;
    if !file.metadata()?.is_file()
        || root.canonicalize()? != root
        || candidate.canonicalize()? != target
        || !opened_at(&file, &target)?
    {
        return Err(invalid());
    }
    Ok(file)
}

#[cfg(target_os = "linux")]
fn opened_at(file: &File, target: &Path) -> io::Result<bool> {
    use std::os::fd::AsRawFd as _;

    let handle_path = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
    Ok(std::fs::read_link(handle_path)? == target)
}

#[cfg(target_vendor = "apple")]
fn opened_at(file: &File, target: &Path) -> io::Result<bool> {
    use std::ffi::{CStr, OsStr, c_int};
    use std::os::fd::AsRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;

    const F_GETPATH: c_int = 50;
    const PATH_MAX: usize = 1024;

    unsafe extern "C" {
        fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
    }

    let mut path = [0; PATH_MAX];
    // SAFETY: The file descriptor is live and path is writable for PATH_MAX bytes.
    if unsafe { fcntl(file.as_raw_fd(), F_GETPATH, path.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let path = CStr::from_bytes_until_nul(&path).map_err(io::Error::other)?;
    Ok(Path::new(OsStr::from_bytes(path.to_bytes())) == target)
}

#[cfg(windows)]
fn opened_at(file: &File, target: &Path) -> io::Result<bool> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::{ffi::OsStringExt as _, io::AsRawHandle as _};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }

    let mut path = vec![0; 32_768];
    // SAFETY: The handle is live and the buffer is writable for the given length.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            0,
        )
    } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(len < path.len() && Path::new(&OsString::from_wide(&path[..len])) == target)
}

#[cfg(all(unix, not(any(target_os = "linux", target_vendor = "apple"))))]
fn opened_at(file: &File, target: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;

    let opened = file.metadata()?;
    let expected = std::fs::symlink_metadata(target)?;
    Ok(expected.is_file() && (opened.dev(), opened.ino()) == (expected.dev(), expected.ino()))
}

#[cfg(not(any(unix, windows)))]
fn opened_at(_file: &File, _target: &Path) -> io::Result<bool> {
    // The opened handle cannot be verified on this platform.
    Ok(false)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn reads_local_links_and_rejects_replacement_of_the_canonical_directory() {
        let temp = tempfile::tempdir().expect("temporary root");
        let original = temp.path().join("themes");
        let displaced = temp.path().join("displaced-themes");
        let other = temp.path().join("other-themes");
        fs::create_dir(&original).expect("original themes directory");
        fs::create_dir(&other).expect("other directory");
        fs::write(original.join("original.json"), "{}").expect("original fixture");
        symlink("original.json", original.join("alias.json")).expect("local alias");
        fs::write(other.join("alias.json"), "[]").expect("independent fixture");

        let scoped = CustomThemeDir::resolve(&original).expect("scope original themes directory");
        assert_eq!(scoped.read("alias").expect("read local alias"), "{}");
        fs::rename(&original, &displaced).expect("move original directory");
        symlink(&other, &original).expect("replace directory with link");
        assert_eq!(
            scoped.read("alias").expect_err("reject changed root"),
            theme_not_found("alias")
        );
    }
}
