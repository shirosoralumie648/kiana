//! Turn-scoped, read-only excerpts from the PM's workspace.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use thiserror::Error;

use crate::subagent::result::sha256_hex;

pub const MAX_PEEK_SOURCE_LINES: usize = 100;
/// Absolute read bound for locating source lines, including skipped lines.
pub const MAX_PEEK_SOURCE_SCAN_BYTES: usize = 8 * 1024 * 1024;

/// Maximum number of source and artifact excerpts combined in one turn.
pub const MAX_PEEKS_PER_TURN: usize = 2;
/// Maximum number of bytes returned by one artifact peek.
pub const MAX_PEEK_BYTES: usize = 4 * 1024;
const MAX_ARTIFACT_ID_BYTES: usize = 256;

/// Artifact peek rejected by path, size, or turn scope rules.
#[derive(Debug, Error)]
pub enum PeekError {
    #[error("peek requires a file path confined to the workspace: {0}")]
    UnsafePath(PathBuf),
    #[error("peek requires a regular file: {0}")]
    NotRegularFile(PathBuf),
    #[error("source lines must form a one-based inclusive range")]
    InvalidLineRange,
    #[error("source excerpt contains invalid UTF-8")]
    NonUtf8Source,
    #[error("artifact ID must be nonblank, at most 256 bytes, and free of control characters")]
    InvalidArtifactId,
    #[error("artifact byte limit must be positive")]
    InvalidArtifactLimit,
    #[error("peek limit reached for this turn; delegate further inspection to a Scout")]
    TurnLimitReached,
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePeek {
    pub text: String,
    pub start_line: usize,
    /// Last line with returned bytes, or `None` for an empty excerpt.
    pub end_line: Option<usize>,
    /// The line range, excerpt size, or line scan hit a hard limit.
    pub truncated: bool,
}

/// Bounded artifact excerpt and its evidence receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactPeek {
    pub bytes: Vec<u8>,
    pub receipt: PeekReceipt,
    /// More bytes exist after this segment.
    pub truncated: bool,
}

/// Source path and range metadata for an artifact peek.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekReceipt {
    pub artifact_id: String,
    pub path: PathBuf,
    pub offset: u64,
    pub length: usize,
    /// SHA-256 of the artifact identity, relative path, offset, and returned bytes.
    pub sha256: String,
}

impl PeekReceipt {
    /// Computes an evidence digest for the supplied excerpt bytes.
    pub fn digest(&self, bytes: &[u8]) -> String {
        let mut input = b"kiana.pm-v2.peek-artifact.v1\0".to_vec();
        for field in [
            self.artifact_id.as_bytes(),
            self.path.as_os_str().as_encoded_bytes(),
        ] {
            input.extend_from_slice(&(field.len() as u64).to_be_bytes());
            input.extend_from_slice(field);
        }
        input.extend_from_slice(&self.offset.to_be_bytes());
        input.extend_from_slice(bytes);
        sha256_hex(&input)
    }
}

/// Create one instance per PM turn. Rejected calls count toward its quota.
#[derive(Debug)]
pub struct PeekTurn {
    root: WorkspaceRoot,
    remaining: usize,
}

impl PeekTurn {
    pub fn new(workspace_root: impl AsRef<Path>) -> Result<Self, PeekError> {
        Ok(Self {
            root: WorkspaceRoot::open(workspace_root.as_ref())?,
            remaining: MAX_PEEKS_PER_TURN,
        })
    }

    /// Return an excerpt from a one-based inclusive range in a UTF-8 source file.
    pub fn peek_source(
        &mut self,
        path: impl AsRef<Path>,
        start_line: usize,
        end_line: usize,
    ) -> Result<SourcePeek, PeekError> {
        let call = self.begin_peek()?;
        if start_line == 0 || start_line > end_line {
            return Err(PeekError::InvalidLineRange);
        }
        let (_, file) = call.open_file(path.as_ref())?;
        let last_line = end_line.min(start_line.saturating_add(MAX_PEEK_SOURCE_LINES - 1));
        let (mut bytes, limited) = read_source(file, start_line, last_line)?;
        if let Err(error) = std::str::from_utf8(&bytes) {
            if !limited || error.error_len().is_some() {
                return Err(PeekError::NonUtf8Source);
            }
            bytes.truncate(error.valid_up_to());
        }
        let text = String::from_utf8(bytes).map_err(|_| PeekError::NonUtf8Source)?;
        let end = text.lines().count().checked_sub(1).map(|n| start_line + n);
        Ok(SourcePeek {
            text,
            start_line,
            end_line: end,
            truncated: limited || last_line < end_line,
        })
    }

    /// Read one bounded byte segment. The host resolves the artifact ID and
    /// corresponding workspace-relative path from its ledger before calling.
    pub fn peek_artifact(
        &mut self,
        artifact_id: &str,
        path: impl AsRef<Path>,
        offset: u64,
        limit: usize,
    ) -> Result<ArtifactPeek, PeekError> {
        let call = self.begin_peek()?;
        if artifact_id.len() > MAX_ARTIFACT_ID_BYTES
            || artifact_id.trim().is_empty()
            || artifact_id.chars().any(char::is_control)
        {
            return Err(PeekError::InvalidArtifactId);
        }
        if limit == 0 {
            return Err(PeekError::InvalidArtifactLimit);
        }
        let (path, mut file) = call.open_file(path.as_ref())?;
        let limit = limit.min(MAX_PEEK_BYTES);
        let mut bytes = Vec::new();
        if offset < file.metadata()?.len() {
            file.seek(SeekFrom::Start(offset))?;
            file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        }
        let truncated = bytes.len() > limit;
        bytes.truncate(limit);
        let mut receipt = PeekReceipt {
            artifact_id: artifact_id.to_owned(),
            path,
            offset,
            length: bytes.len(),
            sha256: String::new(),
        };
        receipt.sha256 = receipt.digest(&bytes);
        Ok(ArtifactPeek {
            bytes,
            receipt,
            truncated,
        })
    }

    /// Reserve one read before validating the requested excerpt.
    pub fn begin_peek(&mut self) -> Result<PeekCall<'_>, PeekError> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(PeekError::TurnLimitReached)?;
        Ok(PeekCall(&self.root))
    }
}

/// A single quota-charged read from a workspace.
pub struct PeekCall<'a>(&'a WorkspaceRoot);

impl PeekCall<'_> {
    /// Open a regular workspace file using the same confinement as artifact peeks.
    pub fn open_file(self, path: &Path) -> Result<(PathBuf, File), PeekError> {
        self.0.open_file(path)
    }
}

fn read_source(file: File, start: usize, end: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut reader = BufReader::new(file.take(MAX_PEEK_SOURCE_SCAN_BYTES as u64 + 1));
    let mut output = Vec::new();
    let mut line = 1;
    let mut scanned = 0;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok((output, false));
        }
        let chunk_len = chunk.len().min(MAX_PEEK_SOURCE_SCAN_BYTES - scanned);
        if chunk_len == 0 {
            return Ok((output, true));
        }
        for &byte in &chunk[..chunk_len] {
            if line >= start {
                if output.len() == MAX_PEEK_BYTES {
                    return Ok((output, true));
                }
                output.push(byte);
            }
            if byte == b'\n' {
                if line == end {
                    return Ok((output, false));
                }
                line += 1;
            }
        }
        reader.consume(chunk_len);
        scanned += chunk_len;
    }
}

fn relative_file(path: &Path) -> Result<PathBuf, PeekError> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part)
                if !part
                    .as_encoded_bytes()
                    .iter()
                    .any(|byte| matches!(byte, 0 | b'\\' | b':')) =>
            {
                normalized.push(part);
            }
            _ => return Err(PeekError::UnsafePath(path.to_owned())),
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(PeekError::UnsafePath(path.to_owned()));
    }
    Ok(normalized)
}

/// A workspace directory handle for opening confined regular files.
#[derive(Debug)]
pub struct WorkspaceRoot(File);

impl WorkspaceRoot {
    pub fn open_file(&self, path: &Path) -> Result<(PathBuf, File), PeekError> {
        let path = relative_file(path)?;
        let file = self.file(&path)?;
        Ok((path, file))
    }

    #[cfg(unix)]
    pub fn open(path: &Path) -> Result<Self, PeekError> {
        use std::os::unix::fs::OpenOptionsExt as _;

        let path = fs::canonicalize(path)?;
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        Ok(Self(root))
    }

    #[cfg(unix)]
    fn file(&self, path: &Path) -> Result<File, PeekError> {
        let file = open_unix_file(&self.0, path).map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP | libc::EXDEV | libc::ENOTDIR) => {
                PeekError::UnsafePath(path.to_owned())
            }
            _ => PeekError::Io(error),
        })?;
        if !file.metadata()?.is_file() {
            return Err(PeekError::NotRegularFile(path.to_owned()));
        }
        #[cfg(target_vendor = "apple")]
        if !apple_handle_path(&file)?.starts_with(apple_handle_path(&self.0)?) {
            return Err(PeekError::UnsafePath(path.to_owned()));
        }
        Ok(file)
    }

    #[cfg(windows)]
    pub fn open(path: &Path) -> Result<Self, PeekError> {
        let path = fs::canonicalize(path)?;
        let root = windows_open(&path)?;
        if !root.metadata()?.is_dir() {
            return Err(PeekError::UnsafePath(path));
        }
        Ok(Self(root))
    }

    #[cfg(windows)]
    fn file(&self, path: &Path) -> Result<File, PeekError> {
        use std::os::windows::fs::MetadataExt as _;

        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let root_path = windows_handle_path(&self.0)?;
        let mut candidate = root_path.clone();
        for part in path {
            candidate.push(part);
            if candidate.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(PeekError::UnsafePath(path.to_owned()));
            }
        }
        let file = windows_open(&candidate)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || !windows_handle_path(&file)?.starts_with(&windows_handle_path(&self.0)?)
        {
            return Err(PeekError::UnsafePath(path.to_owned()));
        }
        if !metadata.is_file() {
            return Err(PeekError::NotRegularFile(path.to_owned()));
        }
        Ok(file)
    }
}

#[cfg(unix)]
fn open_unix_file(root: &File, path: &Path) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd as _, FromRawFd as _};

    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    #[cfg(target_os = "linux")]
    {
        let name = CString::new(path.as_os_str().as_encoded_bytes())?;
        // SAFETY: All fields of `open_how` are integer bitfields.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = flags as u64;
        how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS;
        // SAFETY: The directory, NUL-terminated path, and options are live for the call.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                root.as_raw_fd(),
                name.as_ptr(),
                &how as *const libc::open_how,
                std::mem::size_of_val(&how),
            )
        };
        if fd >= 0 {
            // SAFETY: Successful openat2 returns a newly owned file descriptor.
            return Ok(unsafe { File::from_raw_fd(fd as _) });
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ENOSYS) {
            return Err(error);
        }
    }

    // Older Linux kernels and other Unix systems use directory-relative,
    // no-follow opens throughout, with no unchecked absolute path lookup.
    let mut directory = root.try_clone()?;
    let mut parts = path.iter().peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part.as_encoded_bytes())?;
        let mut component_flags = flags;
        if parts.peek().is_some() {
            component_flags |= libc::O_DIRECTORY;
        }
        // SAFETY: The directory and NUL-terminated component are live for the call.
        let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), component_flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Successful openat returns a newly owned file descriptor.
        directory = unsafe { File::from_raw_fd(fd) };
    }
    Ok(directory)
}

#[cfg(target_vendor = "apple")]
fn apple_handle_path(file: &File) -> io::Result<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::fd::AsRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;

    let mut path = [0; libc::PATH_MAX as usize];
    // SAFETY: The buffer is writable for PATH_MAX bytes, as required by F_GETPATH.
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    let path = CStr::from_bytes_until_nul(&path).map_err(io::Error::other)?;
    Ok(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
}

#[cfg(windows)]
fn windows_open(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(windows)]
fn windows_handle_path(file: &File) -> io::Result<PathBuf> {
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
    // SAFETY: The file supplies a live handle and `path` is writable for the given length.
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
    if len >= path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "peek path too long",
        ));
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..len])))
}
