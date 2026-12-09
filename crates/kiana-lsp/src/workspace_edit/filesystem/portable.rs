//! Portable file identity and directory operations for applying workspace edits.

use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::sync::Arc;

pub(super) type Identity = PathBuf;

#[cfg(windows)]
fn is_link(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
}

#[cfg(not(windows))]
fn is_link(metadata: &Metadata) -> bool {
    metadata.is_symlink()
}

pub(super) fn check_regular_file(metadata: &Metadata) -> io::Result<()> {
    if is_link(metadata) || !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a regular file without links",
        ));
    }
    Ok(())
}

pub(super) struct Handle {
    path: PathBuf,
    #[cfg(windows)]
    ancestors: Vec<Arc<File>>,
}

impl Handle {
    pub(super) fn open(root: &Path) -> io::Result<Self> {
        let mut handle = Self {
            path: PathBuf::new(),
            #[cfg(windows)]
            ancestors: Vec::new(),
        };
        for component in root.components() {
            match component {
                Component::Prefix(_) | Component::RootDir => handle.path.push(component),
                Component::Normal(name) => handle = handle.child(name)?,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid root")),
            }
        }
        Ok(handle)
    }

    pub(super) fn child(&self, name: &OsStr) -> io::Result<Self> {
        let path = self.path.join(name);
        #[cfg(windows)]
        let metadata = {
            use std::os::windows::fs::OpenOptionsExt;

            // Open the reparse point itself and hold the handle without delete
            // sharing, which prevents the directory from being moved or replaced.
            let handle = OpenOptions::new()
                .read(true)
                .share_mode(0x3) // FILE_SHARE_READ | FILE_SHARE_WRITE
                .custom_flags(0x0220_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
                .open(&path)?;
            (handle.metadata()?, handle)
        };
        #[cfg(not(windows))]
        let metadata = fs::symlink_metadata(&path)?;
        #[cfg(windows)]
        let (metadata, handle) = metadata;

        if !metadata.is_dir() || is_link(&metadata) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "expected a directory without links",
            ));
        }
        Ok(Self {
            path,
            #[cfg(windows)]
            ancestors: {
                let mut ancestors = self.ancestors.clone();
                ancestors.push(Arc::new(handle));
                ancestors
            },
        })
    }

    pub(super) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        let path = self.path.join(name);
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        #[cfg(not(windows))]
        check_regular_file(&fs::symlink_metadata(&path)?)?;
        options.open(path)
    }

    pub(super) fn create_file(&self, name: &OsStr) -> io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.path.join(name))
    }

    pub(super) fn replace(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        fs::rename(self.path.join(from), self.path.join(to))
    }

    pub(super) fn remove(&self, name: &OsStr) {
        let _ = fs::remove_file(self.path.join(name));
    }

    pub(super) fn file_identity(&self, name: &OsStr, _metadata: &Metadata) -> io::Result<Identity> {
        self.path.join(name).canonicalize().map(|path| {
            #[cfg(windows)]
            let path = PathBuf::from(path.to_string_lossy().to_lowercase());
            path
        })
    }

    pub(super) fn same_directory(&self, other: &Self) -> io::Result<bool> {
        Ok(self.path == other.path)
    }
}
