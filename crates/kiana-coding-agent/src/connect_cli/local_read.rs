//! Open admitted file paths relative to local directory handles, never through an agent prompt.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;
use kiana_server::mesh_client::{
    MeshControlRequest, MeshLocalCeiling, MeshTaskExecutionOutput, MeshTaskExecutor, MeshTaskStatus,
};
use serde_json::Value;

const MAX_READ_BYTES: usize = 4 * 1024;

pub(super) struct LocalReadExecutor {
    roots: Vec<AllowedRoot>,
}

struct AllowedRoot {
    path: PathBuf,
    directory: platform::Directory,
}

impl LocalReadExecutor {
    pub(super) fn new(enabled: bool, ceiling: &MeshLocalCeiling) -> Result<Self, &'static str> {
        let mut roots = Vec::new();
        if enabled && ceiling.allow_read {
            for path in &ceiling.allowed_workspace_roots {
                roots.push(AllowedRoot {
                    path: path.clone(),
                    directory: platform::open_root(path)
                        .map_err(|_| "could not safely open an --allow-root directory")?,
                });
            }
        }
        Ok(Self { roots })
    }

    fn read(&self, request: &MeshControlRequest) -> Result<String, &'static str> {
        if request.access.write || request.access.execute || request.access.network {
            return Err("This CLI only executes locally admitted read-only file tasks.");
        }
        let file = self
            .roots
            .iter()
            .find_map(|root| {
                let relative = request.workspace_path.strip_prefix(&root.path).ok()?;
                if relative.as_os_str().is_empty()
                    || !relative
                        .components()
                        .all(|part| matches!(part, Component::Normal(_)))
                {
                    return None;
                }
                platform::open_target(&root.directory, relative).ok()
            })
            .ok_or("The file could not be opened within an enabled local read-only root.")?;
        let mut bytes = Vec::new();
        file.take(MAX_READ_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "The local file could not be read.")?;
        if bytes.len() > MAX_READ_BYTES {
            return Err("The local file exceeds the read-only size limit.");
        }
        String::from_utf8(bytes).map_err(|_| "The local file is not UTF-8 text.")
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl MeshTaskExecutor for LocalReadExecutor {
    async fn execute(&self, request: MeshControlRequest) -> MeshTaskExecutionOutput {
        match self.read(&request) {
            Ok(text) => MeshTaskExecutionOutput {
                status: MeshTaskStatus::Completed,
                output: Value::String(text),
                error_message: None,
            },
            Err(error) => MeshTaskExecutionOutput {
                status: MeshTaskStatus::Failed,
                output: Value::Null,
                error_message: Some(error.into()),
            },
        }
    }
}

fn unsafe_path() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

#[cfg(unix)]
mod platform {
    use super::{File, Path, io, unsafe_path};
    use std::ffi::CString;
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    use std::os::unix::fs::MetadataExt as _;

    pub(super) type Directory = File;

    #[cfg(target_os = "linux")]
    const DIRECTORY_FLAGS: libc::c_int =
        libc::O_PATH | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;

    #[cfg(not(target_os = "linux"))]
    const DIRECTORY_FLAGS: libc::c_int =
        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;

    pub(super) fn open_root(path: &Path) -> io::Result<Directory> {
        let relative = path.strip_prefix("/").map_err(|_| unsafe_path())?;
        let mut directory = File::open("/")?;
        for part in relative {
            let name = CString::new(part.as_encoded_bytes())?;
            // SAFETY: The directory and NUL-terminated component are valid for this call.
            let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), DIRECTORY_FLAGS) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: Successful openat returns a new descriptor owned by this function.
            directory = unsafe { File::from_raw_fd(fd) };
        }
        Ok(directory)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn open_target(root: &Directory, path: &Path) -> io::Result<File> {
        use std::fs::OpenOptions;
        use std::os::unix::fs::OpenOptionsExt as _;

        let pinned = confined_open(root, path)?;
        let metadata = pinned.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(unsafe_path());
        }
        // Obtain a readable handle to the pinned inode only after it passes the type check.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(format!("/proc/self/fd/{}", pinned.as_raw_fd()))?;
        let opened = file.metadata()?;
        if (opened.dev(), opened.ino(), opened.nlink()) != (metadata.dev(), metadata.ino(), 1) {
            return Err(unsafe_path());
        }
        Ok(file)
    }

    #[cfg(target_os = "linux")]
    fn confined_open(root: &Directory, path: &Path) -> io::Result<File> {
        let name = CString::new(path.as_os_str().as_encoded_bytes())?;
        // SAFETY: Every field of open_how is an integer field.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = (libc::O_PATH | libc::O_CLOEXEC) as u64;
        how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_XDEV;
        // SAFETY: The descriptor, NUL-terminated name, and open options are valid for this call.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                root.as_raw_fd(),
                name.as_ptr(),
                &how as *const libc::open_how,
                std::mem::size_of_val(&how),
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Successful openat2 returns a new descriptor owned by this function.
        Ok(unsafe { File::from_raw_fd(fd as libc::c_int) })
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn open_target(root: &Directory, path: &Path) -> io::Result<File> {
        const FILE_FLAGS: libc::c_int =
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;

        let root_dev = root.metadata()?.dev();
        let mut current: Option<File> = None;
        let mut parts = path.iter().peekable();
        while let Some(part) = parts.next() {
            let name = CString::new(part.as_encoded_bytes())?;
            let is_leaf = parts.peek().is_none();
            let flags = if is_leaf { FILE_FLAGS } else { DIRECTORY_FLAGS };
            let dir_fd = current
                .as_ref()
                .map_or(root.as_raw_fd(), |dir| dir.as_raw_fd());
            // SAFETY: The directory descriptor and NUL-terminated component are valid for this call.
            let fd = unsafe { libc::openat(dir_fd, name.as_ptr(), flags) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: Successful openat returns a new descriptor owned by this function.
            let file = unsafe { File::from_raw_fd(fd) };
            let metadata = file.metadata()?;
            if metadata.dev() != root_dev {
                return Err(unsafe_path());
            }
            if is_leaf {
                if !metadata.is_file() || metadata.nlink() != 1 {
                    return Err(unsafe_path());
                }
                return Ok(file);
            }
            if !metadata.is_dir() {
                return Err(unsafe_path());
            }
            current = Some(file);
        }
        Err(unsafe_path())
    }
}

#[cfg(windows)]
mod platform {
    use super::{File, Path, PathBuf, io, unsafe_path};
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};

    pub(super) struct Directory {
        path: PathBuf,
        _pinned_ancestors: Vec<File>,
    }

    pub(super) fn open_root(path: &Path) -> io::Result<Directory> {
        let mut ancestors: Vec<_> = path.ancestors().filter(|path| path.has_root()).collect();
        let handles = ancestors
            .drain(..)
            .rev()
            .map(open_directory)
            .collect::<io::Result<_>>()?;
        Ok(Directory {
            path: path.to_owned(),
            _pinned_ancestors: handles,
        })
    }

    pub(super) fn open_target(root: &Directory, path: &Path) -> io::Result<File> {
        let mut apath = root.path.clone();
        let mut handles = Vec::new();
        let mut parts = path.iter().peekable();
        while let Some(part) = parts.next() {
            apath.push(part);
            if parts.peek().is_some() {
                handles.push(open_directory(&apath)?);
            }
        }
        let (pinned, metadata) = open_no_reparse(&apath)?;
        if !metadata.is_file() || !single_link(&pinned)? {
            return Err(unsafe_path());
        }
        reopen_for_read(&pinned)
    }

    fn open_directory(path: &Path) -> io::Result<File> {
        let (file, metadata) = open_no_reparse(path)?;
        if !metadata.is_dir() {
            return Err(unsafe_path());
        }
        Ok(file)
    }

    const FILE_SHARE_READ: u32 = 0x01;
    const FILE_SHARE_WRITE: u32 = 0x02;
    const FILE_SHARE_DELETE: u32 = 0x04;
    const FILE_SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

    fn open_no_reparse(path: &Path) -> io::Result<(File, std::fs::Metadata)> {
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        const FILE_READ_ATTRIBUTES: u32 = 0x80;
        // Allow shared read/write/delete so pinning ancestor directories never causes sharing violations.
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_ALL)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(unsafe_path());
        }
        Ok((file, metadata))
    }

    fn reopen_for_read(file: &File) -> io::Result<File> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn ReOpenFile(file: *mut c_void, access: u32, share: u32, flags: u32) -> *mut c_void;
        }

        const GENERIC_READ: u32 = 0x8000_0000;
        const INVALID_HANDLE: *mut c_void = -1isize as *mut c_void;
        // SAFETY: The original file handle is live and the flags are valid for a regular file.
        let handle = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ, FILE_SHARE_ALL, 0) };
        if handle == INVALID_HANDLE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: ReOpenFile returned a new, uniquely owned handle for this file.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    fn single_link(file: &File) -> io::Result<bool> {
        #[repr(C)]
        struct FileStandardInfo {
            allocation_size: i64,
            end_of_file: i64,
            number_of_links: u32,
            delete_pending: u8,
            directory: u8,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetFileInformationByHandleEx(
                file: *mut c_void,
                class: i32,
                info: *mut c_void,
                size: u32,
            ) -> i32;
        }

        let mut info = std::mem::MaybeUninit::<FileStandardInfo>::uninit();
        // SAFETY: The handle is live, the buffer holds FILE_STANDARD_INFO, and its class is 1.
        let result = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                1,
                info.as_mut_ptr().cast(),
                std::mem::size_of::<FileStandardInfo>() as u32,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Successful FileStandardInfo queries initialize the returned fields.
        Ok(unsafe { info.assume_init() }.number_of_links == 1)
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    use super::{File, Path, io, unsafe_path};

    pub(super) type Directory = File;

    pub(super) fn open_root(_path: &Path) -> io::Result<Directory> {
        Err(unsafe_path())
    }

    pub(super) fn open_target(_root: &Directory, _path: &Path) -> io::Result<File> {
        Err(unsafe_path())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use kiana_server::mesh_client::MeshTaskAccess;
    use kiana_server::rpc_types::RpcCommand;
    use std::fs;

    #[tokio::test]
    async fn live_local_read_checks_the_handle_and_defaults_to_denial() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("inside"), "safe file").unwrap();
        fs::write(root.join("large"), vec![0; MAX_READ_BYTES + 1]).unwrap();
        fs::hard_link(root.join("inside"), root.join("linked")).unwrap();
        fs::write(root.join("separate"), "safe file").unwrap();
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join("nested/deep"), "nested file").unwrap();
        let outside = root.with_file_name("outside");
        fs::write(&outside, "private file").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("symlink")).unwrap();
        std::os::unix::fs::symlink(root.parent().unwrap(), root.join("dir_link")).unwrap();
        let fifo = root.join("fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: The test owns the destination directory and name is NUL-terminated.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);

        let ceiling = MeshLocalCeiling {
            allowed_workspace_roots: vec![root.clone()],
            ..Default::default()
        };
        let request = |workspace_path, write| MeshControlRequest {
            command: RpcCommand::Abort { id: None },
            workspace_path,
            access: MeshTaskAccess {
                write,
                execute: false,
                network: false,
            },
            expires_at_ms: 0,
            ephemeral: true,
        };
        let disabled = LocalReadExecutor::new(false, &ceiling).unwrap();
        assert!(
            disabled
                .read(&request(root.join("separate"), false))
                .is_err()
        );
        let reader = LocalReadExecutor::new(true, &ceiling).unwrap();
        assert_eq!(
            reader
                .execute(request(root.join("separate"), false))
                .await
                .output,
            Value::String("safe file".into()),
        );
        assert_eq!(
            reader
                .execute(request(root.join("nested/deep"), false))
                .await
                .output,
            Value::String("nested file".into()),
        );
        assert!(reader.read(&request(root.join("separate"), true)).is_err());
        for excluded in [
            outside,
            root.join("linked"),
            root.join("symlink"),
            root.join("dir_link/outside"),
            root.join("large"),
            fifo,
        ] {
            let result = reader.execute(request(excluded, false)).await;
            assert_eq!(result.status, MeshTaskStatus::Failed);
            assert_eq!(result.output, Value::Null);
        }
    }
}
