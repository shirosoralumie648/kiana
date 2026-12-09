use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

pub(super) fn relative_path(path: &Path) -> io::Result<()> {
    let mut has_name = false;
    for component in path.components() {
        match component {
            Component::Normal(name) => {
                // Reject drive-relative names and alternate data stream syntax on all platforms.
                if name.to_string_lossy().contains(':') {
                    return Err(unsafe_path(path));
                }
                has_name = true;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(unsafe_path(path));
            }
        }
    }
    if !has_name {
        return Err(unsafe_path(path));
    }
    Ok(())
}

fn unsafe_path(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("unsafe workspace path `{}`", path.display()),
    )
}

pub(super) struct WorkspaceFiles {
    root: PathBuf,
    #[cfg(unix)]
    root_fd: File,
}

pub(super) enum EntryKind {
    Directory,
    File,
    Unsafe,
}

impl WorkspaceFiles {
    pub(super) fn open(root: &Path) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(root)?;
        if is_link(&metadata) || !metadata.is_dir() {
            return Err(unsafe_path(root));
        }
        let root = root.canonicalize()?;
        #[cfg(unix)]
        let root_fd = {
            use rustix::fs::{Mode, OFlags, open};
            use std::os::unix::fs::MetadataExt;
            let root_fd = File::from(open(
                &root,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY,
                Mode::empty(),
            )?);
            let opened = root_fd.metadata()?;
            if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
                return Err(unsafe_path(&root));
            }
            root_fd
        };
        Ok(Self {
            root,
            #[cfg(unix)]
            root_fd,
        })
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// Check each existing component and require its canonical path to be strictly inside the root.
    /// On Unix the actual open also resolves each component relative to the pinned directory.
    pub(super) fn safe_join(&self, path: &Path) -> io::Result<PathBuf> {
        relative_path(path)?;
        let mut target = self.root.clone();
        for component in path.components() {
            let Component::Normal(name) = component else {
                continue;
            };
            target.push(name);
            match fs::symlink_metadata(&target) {
                Ok(metadata) => {
                    if is_link(&metadata) {
                        return Err(unsafe_path(path));
                    }
                    let canonical = target.canonicalize()?;
                    if canonical == self.root || !canonical.starts_with(&self.root) {
                        return Err(unsafe_path(path));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(target)
    }

    pub(super) fn exists(&self, path: &Path) -> io::Result<bool> {
        match fs::symlink_metadata(self.safe_join(path)?) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn read_file(&self, path: &Path) -> io::Result<File> {
        self.open_file(path, false)
    }

    pub(super) fn read_text(&self, path: &Path) -> io::Result<String> {
        let mut text = String::new();
        self.read_file(path)?.read_to_string(&mut text)?;
        Ok(text)
    }

    pub(super) fn write_file(&self, path: &Path) -> io::Result<File> {
        let file = self.open_file(path, true)?;
        // Validate regular-file type and link count before truncating an existing file.
        file.set_len(0)?;
        Ok(file)
    }

    #[cfg(unix)]
    pub(super) fn list(&self, path: &Path) -> io::Result<Vec<(OsString, EntryKind)>> {
        use rustix::fs::{AtFlags, Dir, FileType, statat};
        use std::os::unix::ffi::OsStrExt;

        let directory = if path.as_os_str().is_empty() {
            self.root_fd.try_clone()?
        } else {
            self.safe_join(path)?;
            let path: PathBuf = path
                .components()
                .filter(|part| matches!(part, Component::Normal(_)))
                .collect();
            self.open_parent(path.components(), false)?
        };
        let mut entries = Vec::new();
        for entry in Dir::read_from(&directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let stat = statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let kind = match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => EntryKind::Directory,
                FileType::RegularFile => EntryKind::File,
                _ => EntryKind::Unsafe,
            };
            entries.push((
                std::ffi::OsStr::from_bytes(name.to_bytes()).to_owned(),
                kind,
            ));
        }
        Ok(entries)
    }

    #[cfg(not(unix))]
    pub(super) fn list(&self, path: &Path) -> io::Result<Vec<(OsString, EntryKind)>> {
        let directory = if path.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.safe_join(path)?
        };
        fs::read_dir(directory)?
            .map(|entry| {
                let entry = entry?;
                let metadata = fs::symlink_metadata(entry.path())?;
                let kind = if is_link(&metadata) {
                    EntryKind::Unsafe
                } else if metadata.is_dir() {
                    EntryKind::Directory
                } else if metadata.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Unsafe
                };
                Ok((entry.file_name(), kind))
            })
            .collect()
    }

    #[cfg(unix)]
    fn open_file(&self, path: &Path, write: bool) -> io::Result<File> {
        use rustix::fs::{Mode, OFlags, openat};
        let checked = self.safe_join(path)?;
        match fs::symlink_metadata(&checked) {
            Ok(metadata) if !metadata.is_file() => return Err(unsafe_path(path)),
            Ok(_) => {}
            Err(error) if write && error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let relative = checked.strip_prefix(&self.root).map_err(io::Error::other)?;
        let mut components = relative.components();
        let name = components.next_back().ok_or_else(|| unsafe_path(path))?;
        let dir = self.open_parent(components, write)?;
        let common = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let (flags, mode) = if write {
            (
                common | OFlags::WRONLY | OFlags::CREATE,
                Mode::RUSR | Mode::WUSR,
            )
        } else {
            (common | OFlags::RDONLY, Mode::empty())
        };
        #[cfg(target_os = "linux")]
        let anchored = {
            use rustix::fs::{ResolveFlags, openat2};
            use rustix::io::Errno;
            match openat2(
                &self.root_fd,
                relative,
                flags,
                mode,
                ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
            ) {
                Err(Errno::NOSYS | Errno::OPNOTSUPP | Errno::INVAL) => {
                    openat(dir, name.as_os_str(), flags, mode)
                }
                result => result,
            }
        };
        #[cfg(not(target_os = "linux"))]
        let anchored = openat(dir, name.as_os_str(), flags, mode);
        regular_file(File::from(anchored?), path)
    }

    #[cfg(unix)]
    fn open_parent(&self, components: std::path::Components<'_>, create: bool) -> io::Result<File> {
        use rustix::fs::{Mode, OFlags, mkdirat, openat};
        use rustix::io::Errno;
        let dirs = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY;
        let mut directory = self.root_fd.try_clone()?;
        for component in components {
            let name = component.as_os_str();
            let next = match openat(&directory, name, dirs, Mode::empty()) {
                Err(Errno::NOENT) if create => {
                    match mkdirat(&directory, name, Mode::RWXU) {
                        Ok(()) | Err(Errno::EXIST) => {}
                        Err(error) => return Err(error.into()),
                    }
                    openat(&directory, name, dirs, Mode::empty())
                }
                result => result,
            };
            directory = File::from(next?);
        }
        Ok(directory)
    }

    #[cfg(not(unix))]
    fn open_file(&self, path: &Path, write: bool) -> io::Result<File> {
        let target = self.safe_join(path)?;
        if write && let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
            self.safe_join(path)?;
        }
        let mut options = fs::OpenOptions::new();
        options.read(!write).write(write).create(write);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options.open(&target)?;
        self.safe_join(path)?;
        regular_file(file, path)
    }
}

fn regular_file(file: File, path: &Path) -> io::Result<File> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(unsafe_path(path));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(unsafe_path(path));
        }
    }
    Ok(file)
}

pub(super) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}
