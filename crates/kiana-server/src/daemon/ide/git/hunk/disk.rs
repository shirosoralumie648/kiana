//! Reads and writes regular-file snapshots used when applying a selected hunk.

use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::path::Path;

use hyper::StatusCode;

use super::super::super::{IdeError, files, paths::Directory};
use super::super::git_conflict;
use super::patch::{ChangeKind, SelectedHunk, stale_hunk};

const MAX_SNAPSHOT: u64 = 1024 * 1024;

#[derive(Clone)]
pub(super) enum DiskState {
    Absent,
    File {
        bytes: Vec<u8>,
        permissions: Option<Permissions>,
        executable: bool,
    },
}

impl DiskState {
    pub(super) fn read(target: &Path) -> Result<Self, IdeError> {
        let (_directory, target) = Directory::entry(target)?;
        Self::read_entry(&target)
    }

    fn read_entry(target: &Path) -> Result<Self, IdeError> {
        let file = match target.symlink_metadata() {
            Ok(_) => files::open_regular(target)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::Absent),
            Err(error) => return Err(error.into()),
        };
        let metadata = file.metadata()?;
        if metadata.len() > MAX_SNAPSHOT {
            return Err(snapshot_limit());
        }
        let permissions = metadata.permissions();
        let mut bytes = Vec::new();
        file.take(MAX_SNAPSHOT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SNAPSHOT {
            return Err(snapshot_limit());
        }
        Ok(Self::File {
            bytes,
            executable: executable_permissions(&permissions),
            permissions: Some(permissions),
        })
    }

    pub(super) fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Absent => None,
            Self::File { bytes, .. } => Some(bytes),
        }
    }

    pub(super) fn reverse(&self, hunk: &SelectedHunk) -> Result<Self, IdeError> {
        let (mut old, new) = patch_sides(&hunk.patch)?;
        let bytes = self.bytes().unwrap_or_default();
        let lines_before = if hunk.new_lines == 0 {
            hunk.new_start
        } else {
            hunk.new_start.saturating_sub(1)
        };
        let prefix = line_offset(bytes, lines_before).ok_or_else(stale_hunk)?;
        let remainder = if let Some(remainder) = bytes[prefix..].strip_prefix(new.as_slice()) {
            remainder
        } else if uses_crlf(bytes) && !uses_crlf(&new) {
            old = with_crlf(&old);
            bytes[prefix..]
                .strip_prefix(with_crlf(&new).as_slice())
                .ok_or_else(stale_hunk)?
        } else {
            return Err(stale_hunk());
        };
        let reverted = [&bytes[..prefix], old.as_slice(), remainder].concat();
        if reverted.len() as u64 > MAX_SNAPSHOT {
            return Err(snapshot_limit());
        }
        match (self, &hunk.kind) {
            (Self::File { .. }, ChangeKind::New(_)) if reverted.is_empty() => Ok(Self::Absent),
            (
                Self::File {
                    permissions,
                    executable,
                    ..
                },
                ChangeKind::Edit,
            ) => Ok(Self::File {
                bytes: reverted,
                permissions: permissions.clone(),
                executable: *executable,
            }),
            (Self::Absent, ChangeKind::Delete(mode)) => Ok(Self::File {
                bytes: reverted,
                permissions: None,
                executable: *mode == "100755",
            }),
            _ => Err(stale_hunk()),
        }
    }

    pub(super) fn install(&self, target: &Path, expected: &Self) -> Result<(), IdeError> {
        let (directory, target) = Directory::entry(target)?;
        let current = Self::read_entry(&target)?;
        if current.bytes() != expected.bytes() || current.mode() != expected.mode() {
            return Err(git_conflict(
                "The worktree file changed after the hunk action",
            ));
        }
        match (self, current) {
            (Self::Absent, Self::File { .. }) => fs::remove_file(target).map_err(Into::into),
            (Self::File { bytes, .. }, Self::File { bytes: current, .. }) => {
                files::replace_file(&directory, &target, bytes, &files::etag(&current))
            }
            (
                Self::File {
                    bytes,
                    permissions,
                    executable,
                },
                Self::Absent,
            ) => create(
                &directory,
                &target,
                bytes,
                permissions.as_ref(),
                *executable,
            ),
            (Self::Absent, Self::Absent) => Ok(()),
        }
    }

    fn mode(&self) -> Option<bool> {
        match self {
            Self::Absent => None,
            Self::File { executable, .. } => Some(*executable),
        }
    }
}

pub(super) fn executable(target: &Path) -> bool {
    target
        .metadata()
        .is_ok_and(|metadata| executable_permissions(&metadata.permissions()))
}

fn executable_permissions(permissions: &Permissions) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.mode() & 0o100 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = permissions;
        false
    }
}

fn create(
    directory: &Directory,
    target: &Path,
    bytes: &[u8],
    permissions: Option<&Permissions>,
    executable: bool,
) -> Result<(), IdeError> {
    let temporary = directory
        .path()
        .join(format!(".kiana-hunk-{}", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if executable { 0o755 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    let mut file = options.open(&temporary)?;
    let result = (|| {
        file.write_all(bytes)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions.clone())?;
        }
        file.sync_all()?;
        fs::hard_link(&temporary, target)?;
        Ok(())
    })();
    let _ = fs::remove_file(&temporary);
    result
}

pub(in crate::daemon::transport::ide) fn patch_sides(
    patch: &str,
) -> Result<(Vec<u8>, Vec<u8>), IdeError> {
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut previous = None;
    for line in patch
        .as_bytes()
        .split_inclusive(|byte| *byte == b'\n')
        .skip(1)
    {
        let (&kind, bytes) = line.split_first().ok_or_else(stale_hunk)?;
        match kind {
            b' ' => {
                before.extend(bytes);
                after.extend(bytes);
            }
            b'-' => before.extend(bytes),
            b'+' => after.extend(bytes),
            b'\\' if bytes.starts_with(b" No newline at end of file") => {
                if matches!(previous, Some(b'-' | b' ')) {
                    before.pop();
                }
                if matches!(previous, Some(b'+' | b' ')) {
                    after.pop();
                }
            }
            _ => return Err(stale_hunk()),
        }
        previous = Some(kind);
    }
    Ok((before, after))
}

fn line_offset(bytes: &[u8], count: u64) -> Option<usize> {
    let mut offset = 0;
    for _ in 0..count {
        let line = bytes.get(offset..).filter(|part| !part.is_empty())?;
        offset += line
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(line.len(), |end| end + 1);
    }
    Some(offset)
}

fn uses_crlf(bytes: &[u8]) -> bool {
    bytes.windows(2).any(|pair| pair == b"\r\n")
}

fn with_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut normalized = Vec::new();
    for byte in bytes.iter().copied() {
        if byte == b'\n' && normalized.last() != Some(&b'\r') {
            normalized.push(b'\r');
        }
        normalized.push(byte);
    }
    normalized
}

fn snapshot_limit() -> IdeError {
    IdeError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "E_FILE_TOO_LARGE",
        "File exceeds the Git hunk snapshot limit",
    )
}
