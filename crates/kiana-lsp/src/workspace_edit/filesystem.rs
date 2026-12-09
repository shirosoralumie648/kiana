//! Snapshots editable files and stages replacements using platform file handles.

use std::ffi::{OsStr, OsString};
use std::fs::{File, FileTimes, Metadata, Permissions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::SystemTime;

#[cfg(not(unix))]
#[path = "filesystem/portable.rs"]
mod platform;
#[cfg(unix)]
#[path = "filesystem/unix.rs"]
mod platform;

static TEMPORARY_NAMES: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileStamp {
    pub(super) modified: Option<SystemTime>,
    permissions: Permissions,
    size: u64,
    #[cfg(unix)]
    identity: platform::Identity,
}

impl FileStamp {
    fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            modified: metadata.modified().ok(),
            permissions: metadata.permissions(),
            size: metadata.len(),
            #[cfg(unix)]
            identity: platform::file_identity(metadata),
        }
    }
}

pub(super) struct Snapshot {
    pub(super) contents: String,
    pub(super) permissions: Permissions,
    pub(super) stamp: FileStamp,
    pub(super) identity: platform::Identity,
}

pub(super) struct Directory {
    root: PathBuf,
    handle: Arc<platform::Handle>,
}

impl Directory {
    pub(super) fn open(root: &Path) -> io::Result<Self> {
        Ok(Self {
            root: root.to_owned(),
            handle: Arc::new(platform::Handle::open(root)?),
        })
    }

    pub(super) fn target(&self, relative: &Path) -> io::Result<Target> {
        let current = platform::Handle::open(&self.root)?;
        if !self.handle.same_directory(&current)? {
            return Err(io::Error::other("workspace directory changed"));
        }
        let mut parent = Arc::new(current);
        let mut components = relative.components().peekable();
        while let Some(Component::Normal(name)) = components.next() {
            if components.peek().is_none() {
                return Ok(Target {
                    parent,
                    name: name.to_owned(),
                });
            }
            parent = Arc::new(parent.child(name)?);
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a file path relative to the workspace",
        ))
    }
}

pub(super) struct Target {
    parent: Arc<platform::Handle>,
    name: OsString,
}

impl Target {
    pub(super) fn snapshot(&self) -> io::Result<Snapshot> {
        let mut file = self.parent.open_file(&self.name)?;
        let metadata = file.metadata()?;
        platform::check_regular_file(&metadata)?;
        if metadata.permissions().readonly() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "edit target is read-only",
            ));
        }
        let initial = FileStamp::from_metadata(&metadata);
        let mut contents = String::new();
        file.read_to_string(&mut contents)?;
        let stamp = FileStamp::from_metadata(&file.metadata()?);
        if initial != stamp || stamp.size != contents.len() as u64 {
            return Err(io::Error::other("target changed while reading"));
        }
        Ok(Snapshot {
            contents,
            permissions: metadata.permissions(),
            stamp,
            identity: self.parent.file_identity(&self.name, &metadata)?,
        })
    }

    pub(super) fn same_parent(&self, other: &Self) -> io::Result<bool> {
        self.parent.same_directory(&other.parent)
    }

    pub(super) fn stage(
        &self,
        contents: &[u8],
        permissions: Permissions,
        modified: Option<SystemTime>,
    ) -> io::Result<(TemporaryFile, FileStamp)> {
        let (mut temporary, mut file) = TemporaryFile::new(Arc::clone(&self.parent))?;
        file.write_all(contents)?;
        file.set_permissions(permissions)?;
        if let Some(modified) = modified {
            file.set_times(FileTimes::new().set_modified(modified))?;
        }
        file.sync_all()?;
        let stamp = FileStamp::from_metadata(&file.metadata()?);
        temporary.stamp = Some(stamp.clone());
        Ok((temporary, stamp))
    }
}

pub(super) struct TemporaryFile {
    parent: Arc<platform::Handle>,
    name: Option<OsString>,
    stamp: Option<FileStamp>,
}

impl TemporaryFile {
    fn new(parent: Arc<platform::Handle>) -> io::Result<(Self, File)> {
        for _ in 0..128 {
            let id = TEMPORARY_NAMES.fetch_add(1, Ordering::Relaxed);
            let name = OsString::from(format!(".kiana-lsp-edit-{}-{id}", std::process::id()));
            match parent.create_file(&name) {
                Ok(file) => {
                    return Ok((
                        Self {
                            parent,
                            name: Some(name),
                            stamp: None,
                        },
                        file,
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no temporary file name available",
        ))
    }

    pub(super) fn publish(&mut self, target: &Target) -> io::Result<()> {
        let name = self.name.as_deref().expect("temporary file already moved");
        if self.stamp.as_ref() != Some(&self.current_stamp(name)?) {
            return Err(io::Error::other("staged file changed"));
        }
        self.parent.replace(name, &target.name)?;
        self.name = None;
        Ok(())
    }

    fn current_stamp(&self, name: &OsStr) -> io::Result<FileStamp> {
        let metadata = self.parent.open_file(name)?.metadata()?;
        platform::check_regular_file(&metadata)?;
        Ok(FileStamp::from_metadata(&metadata))
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if let Some(name) = self.name.as_deref() {
            let owns_entry = match self.stamp.as_ref() {
                Some(stamp) => self
                    .current_stamp(name)
                    .is_ok_and(|actual| stamp == &actual),
                None => true,
            };
            if owns_entry {
                self.parent.remove(name);
            }
        }
    }
}

pub(super) fn valid_name(name: &OsStr) -> bool {
    #[cfg(windows)]
    {
        // Exclude alternate data streams and ambiguous legacy Win32 path spellings.
        let name = name.to_string_lossy();
        !name.contains(':') && !name.ends_with(['.', ' '])
    }
    #[cfg(not(windows))]
    {
        !name.as_encoded_bytes().contains(&0)
    }
}
