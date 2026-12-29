//! Open each source path component without following links.

use std::path::Path;

use kiana_tools::read::ToolOperationError;
use tokio::io::AsyncReadExt;

#[cfg(unix)]
fn open(path: &Path) -> std::io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, openat};
    use std::path::Component;

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut dir = rustix::fs::open("/", flags | OFlags::DIRECTORY, Mode::empty())?;
    let mut parts = parts.peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        let next_flags = if parts.peek().is_some() {
            flags | OFlags::DIRECTORY
        } else {
            flags
        };
        dir = openat(&dir, name, next_flags, Mode::empty())?;
    }
    let file = std::fs::File::from(dir);
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

#[cfg(windows)]
fn open(path: &Path) -> std::io::Result<std::fs::File> {
    use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
    use cap_std::fs::{Dir, OpenOptions};
    use std::path::{Component, PathBuf};

    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut root = PathBuf::from(prefix.as_os_str());
    root.push(std::path::MAIN_SEPARATOR_STR);
    let mut dir = Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    let mut parts = parts.peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        if parts.peek().is_some() {
            dir = dir.open_dir_nofollow(name)?;
        } else {
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No);
            let file = dir.open_with(name, &options)?.into_std();
            if !file.metadata()?.is_file() {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
            return Ok(file);
        }
    }
    Err(std::io::ErrorKind::InvalidInput.into())
}

#[cfg(not(any(unix, windows)))]
fn open(_path: &Path) -> std::io::Result<std::fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "restricted batch source reads are unavailable on this platform",
    ))
}

pub(super) async fn read(
    path: &Path,
    limit: u64,
    prefix_only: bool,
) -> Result<Vec<u8>, ToolOperationError> {
    let owned = path.to_owned();
    let file = tokio::task::spawn_blocking(move || open(&owned))
        .await
        .map_err(|error| ToolOperationError::new(error.to_string()))?
        .map_err(|error| ToolOperationError::from_io("open", path, error))?;
    let mut bytes = Vec::new();
    tokio::fs::File::from_std(file)
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| ToolOperationError::from_io("read", path, error))?;
    if bytes.len() as u64 > limit && prefix_only {
        bytes.truncate(limit as usize);
    } else if bytes.len() as u64 > limit {
        return Err(ToolOperationError::with_code(
            "file_too_large",
            "batch source exceeds the read limit",
        ));
    }
    Ok(bytes)
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::read;

    #[tokio::test(flavor = "current_thread")]
    async fn reads_file_and_enforces_byte_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.txt");
        std::fs::write(&path, b"hello").unwrap();
        assert_eq!(read(&path, 5, false).await.unwrap(), b"hello");
        assert_eq!(read(&path, 3, true).await.unwrap(), b"hel");
        let error = read(&path, 3, false).await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("file_too_large"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn rejects_directory_and_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read(dir.path(), 10, false).await.is_err());
        assert!(
            read(&dir.path().join("missing.txt"), 10, false)
                .await
                .is_err()
        );
    }
}

#[cfg(all(test, unix))]
mod handle_tests {
    #[test]
    fn opened_handle_keeps_original_file_after_path_replacement() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.txt");
        std::fs::write(&path, b"original").unwrap();
        let mut file = super::open(&path).unwrap();
        std::fs::rename(&path, dir.path().join("previous.txt")).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"original");
    }
}

#[cfg(all(test, windows))]
mod windows_replacement_tests {
    use std::os::windows::fs::{symlink_dir, symlink_file};

    #[tokio::test(flavor = "current_thread")]
    async fn rejects_replaced_file_reparse_point() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.txt");
        let replacement = dir.path().join("replacement.txt");
        std::fs::write(&source, b"original").unwrap();
        std::fs::write(&replacement, b"replacement").unwrap();
        assert_eq!(super::read(&source, 100, false).await.unwrap(), b"original");
        std::fs::remove_file(&source).unwrap();
        symlink_file(&replacement, &source)
            .expect("Windows test runner must permit creation of file symlinks");
        assert!(super::read(&source, 100, false).await.is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn rejects_replaced_parent_reparse_point() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("parent");
        let replacement = dir.path().join("replacement");
        std::fs::create_dir(&parent).unwrap();
        std::fs::create_dir(&replacement).unwrap();
        std::fs::write(parent.join("source.txt"), b"original").unwrap();
        std::fs::write(replacement.join("source.txt"), b"replacement").unwrap();
        let source = parent.join("source.txt");
        assert_eq!(super::read(&source, 100, false).await.unwrap(), b"original");
        std::fs::remove_file(&source).unwrap();
        std::fs::remove_dir(&parent).unwrap();
        symlink_dir(&replacement, &parent)
            .expect("Windows test runner must permit creation of directory symlinks");
        assert!(super::read(&source, 100, false).await.is_err());
    }
}
