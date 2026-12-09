//! Prepare a private sibling of the destination, then publish it in one filesystem operation.

use std::fs::{self, Metadata, OpenOptions, Permissions};
use std::io::{self, Write};
use std::path::Path;

use crate::read::ToolOperationError;

pub(crate) fn reject_terminal_link(path: &Path) -> Result<(), ToolOperationError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => reject_link_metadata(path, &metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ToolOperationError::from_io("open", path, error)),
    }
}

fn reject_link_metadata(path: &Path, metadata: &Metadata) -> Result<(), ToolOperationError> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ToolOperationError::new(format!(
                "refusing to write to a reparse point: {}",
                path.display()
            )));
        }
    }
    if metadata.is_symlink() {
        #[cfg(unix)]
        let error = io::Error::from_raw_os_error(libc::ELOOP);
        #[cfg(not(unix))]
        let error = io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to write to a symlink",
        );
        return Err(ToolOperationError::from_io("open", path, error));
    }
    Ok(())
}

pub(crate) async fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), ToolOperationError> {
    write_atomic_with_permissions(path, contents, None)
        .await
        .map_err(|(mut error, published)| {
            if published {
                error
                    .message
                    .push_str(" (the replacement was already published)");
            }
            error
        })
}

/// The boolean on error says whether publication succeeded before a directory sync failed.
pub(crate) async fn write_atomic_with_permissions(
    path: &Path,
    contents: &[u8],
    permissions: Option<Permissions>,
) -> Result<(), (ToolOperationError, bool)> {
    let stage_path = path.to_path_buf();
    let bytes = contents.to_vec();
    let staged =
        tokio::task::spawn_blocking(move || StagedWrite::prepare(&stage_path, &bytes, permissions))
            .await
            .map_err(|error| (ToolOperationError::new(error.to_string()), false))?
            .map_err(|error| (error, false))?;
    // Dropping the future during preparation can only discard a temporary file.
    // Commit synchronously so publication cannot race with release of the file mutation queue.
    staged.commit(path)
}

struct StagedWrite {
    file: tempfile::NamedTempFile,
    original: Option<Metadata>,
    #[cfg(unix)]
    directory: Option<fs::File>,
    #[cfg(windows)]
    permissions: Option<Permissions>,
}

impl StagedWrite {
    fn prepare(
        path: &Path,
        bytes: &[u8],
        permissions: Option<Permissions>,
    ) -> Result<Self, ToolOperationError> {
        let open_error = |error| ToolOperationError::from_io("open", path, error);
        let write_error = |error| ToolOperationError::from_io_without_path("write", error);
        let original = target_metadata(path)?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        #[cfg(unix)]
        let directory = directory_for_sync(parent).map_err(open_error)?;
        let permissions = match permissions.or_else(|| original.as_ref().map(Metadata::permissions))
        {
            Some(permissions) => Some(permissions),
            None => creation_permissions(parent).map_err(open_error)?,
        };
        let mut file = tempfile::Builder::new()
            .prefix(".kiana-write-")
            .tempfile_in(parent)
            .map_err(open_error)?;
        file.write_all(bytes).map_err(write_error)?;
        #[cfg(not(windows))]
        if let Some(permissions) = permissions {
            file.as_file()
                .set_permissions(permissions)
                .map_err(write_error)?;
        }
        file.as_file().sync_all().map_err(write_error)?;
        Ok(Self {
            file,
            original,
            #[cfg(unix)]
            directory,
            #[cfg(windows)]
            permissions,
        })
    }

    fn commit(self, path: &Path) -> Result<(), (ToolOperationError, bool)> {
        let current = target_metadata(path).map_err(|error| (error, false))?;
        if !same_target(self.original.as_ref(), current.as_ref()) {
            return Err((
                ToolOperationError::new(format!(
                    "write target changed while the replacement was prepared: {}",
                    path.display()
                )),
                false,
            ));
        }
        // Publication replaces the directory entry. A concurrent symlink swap
        // after the check cannot turn this into a write through the symlink.
        #[cfg(not(windows))]
        let result = if self.original.is_some() {
            self.file.persist(path)
        } else {
            self.file.persist_noclobber(path)
        }
        .map(drop)
        .map_err(|error| error.error);
        #[cfg(windows)]
        let result = publish_windows(self.file, path, self.original.is_some(), self.permissions);
        result.map_err(|error| (ToolOperationError::from_io("rename", path, error), false))?;

        #[cfg(unix)]
        if let Some(directory) = self.directory {
            directory
                .sync_all()
                .map_err(|error| (ToolOperationError::from_io("fsync", path, error), true))?;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn directory_for_sync(parent: &Path) -> io::Result<Option<fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;

    match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)
    {
        Ok(file) => Ok(Some(file)),
        // A directory can permit creation by name while denying enumeration.
        // The staged file is still synced before publication in this case.
        Err(error)
            if error.kind() == io::ErrorKind::PermissionDenied
                && fs::symlink_metadata(parent).is_ok_and(|metadata| metadata.is_dir()) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn target_metadata(path: &Path) -> Result<Option<Metadata>, ToolOperationError> {
    let open_error = |error| ToolOperationError::from_io("open", path, error);
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(open_error(error)),
    };
    reject_link_metadata(path, &metadata)?;
    require_regular_file(&metadata).map_err(open_error)?;

    // Check the same write access the in-place implementation required,
    // without modifying the file. A concurrent link swap must fail this open.
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let opened = options
        .open(path)
        .map_err(open_error)?
        .metadata()
        .map_err(open_error)?;
    reject_link_metadata(path, &opened)?;
    require_regular_file(&opened).map_err(open_error)?;
    Ok(Some(opened))
}

fn require_regular_file(metadata: &Metadata) -> io::Result<()> {
    if metadata.is_file() {
        Ok(())
    } else if metadata.is_dir() {
        Err(io::ErrorKind::IsADirectory.into())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "write target must be a regular file",
        ))
    }
}

fn same_target(before: Option<&Metadata>, after: Option<&Metadata>) -> bool {
    match (before, after) {
        (None, None) => true,
        (Some(before), Some(after)) => {
            before.len() == after.len()
                && before.modified().ok() == after.modified().ok()
                && same_file_identity(before, after)
        }
        _ => false,
    }
}

#[cfg(unix)]
fn same_file_identity(before: &Metadata, after: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (
        before.dev(),
        before.ino(),
        before.ctime(),
        before.ctime_nsec(),
    ) == (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
}

#[cfg(not(unix))]
fn same_file_identity(before: &Metadata, after: &Metadata) -> bool {
    before.created().ok() == after.created().ok()
}

#[cfg(unix)]
fn creation_permissions(parent: &Path) -> io::Result<Option<Permissions>> {
    use std::os::unix::fs::PermissionsExt;

    // Ask the filesystem to apply its normal creation mode and umask without
    // reading or changing the process-wide umask. The probe never contains data.
    let probe = tempfile::Builder::new()
        .prefix(".kiana-mode-")
        .permissions(Permissions::from_mode(0o666))
        .tempfile_in(parent)?;
    let permissions = probe.as_file().metadata()?.permissions();
    probe.close()?;
    Ok(Some(permissions))
}

#[cfg(not(unix))]
fn creation_permissions(_parent: &Path) -> io::Result<Option<Permissions>> {
    Ok(None)
}

#[cfg(windows)]
fn publish_windows(
    staged: tempfile::NamedTempFile,
    path: &Path,
    overwrite: bool,
    permissions: Option<Permissions>,
) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    // tempfile's persist resets file attributes before rename. Clear the
    // temporary attribute first so the inherited permissions survive publish.
    let (file, name) = staged.keep().map_err(|error| error.error)?;
    let mut cleanup = tempfile::TempPath::try_from_path(name)?;
    let prepare = (|| {
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()
    })();
    drop(file);
    prepare?;

    let native = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let source = native(&cleanup);
    let target = native(path);
    let flags = MOVEFILE_WRITE_THROUGH
        | if overwrite {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    // SAFETY: the buffers own their NUL-terminated paths for the lifetime of the call.
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    cleanup.disable_cleanup(true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn windows_publication_releases_the_staged_file_and_cleans_on_failure() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("existing.txt");
        fs::write(&destination, b"original").unwrap();

        let mut staged = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        staged.write_all(b"replacement").unwrap();
        let staged_path = staged.path().to_owned();
        publish_windows(staged, &destination, true, None).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"replacement");
        assert!(!staged_path.exists());

        let staged = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        let staged_path = staged.path().to_owned();
        assert!(publish_windows(staged, &destination, false, None).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"replacement");
        assert!(!staged_path.exists());
    }

    #[test]
    fn abrupt_exit_after_stage_preserves_original() {
        const STAGE_DEST: &str = "KIANA_TEST_ATOMIC_WRITE_STAGE_DEST";
        if let Some(path) = std::env::var_os(STAGE_DEST) {
            let _staged = StagedWrite::prepare(Path::new(&path), b"new contents", None).unwrap();
            // End the process at the publication boundary without running destructors.
            std::process::exit(77);
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file.txt");
        fs::write(&path, b"old contents").unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "atomic_write::tests::abrupt_exit_after_stage_preserves_original",
            ])
            .env(STAGE_DEST, &path)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(77));
        assert_eq!(fs::read(&path).unwrap(), b"old contents");
    }

    #[test]
    fn a_new_destination_cannot_overwrite_a_concurrently_created_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file.txt");
        let staged = StagedWrite::prepare(&path, b"prepared contents", None).unwrap();
        fs::write(&path, b"newly created contents").unwrap();

        assert!(!staged.commit(&path).unwrap_err().1);
        assert_eq!(fs::read(&path).unwrap(), b"newly created contents");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn publish_replaces_the_inode_and_inherits_permissions() {
        use std::io::Read;
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file.txt");
        fs::write(&path, b"old contents").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o751)).unwrap();
        let mut old_file = fs::File::open(&path).unwrap();

        write_atomic(&path, b"new contents").await.unwrap();

        let mut old_contents = Vec::new();
        old_file.read_to_end(&mut old_contents).unwrap();
        assert_eq!(old_contents, b"old contents");
        assert_eq!(fs::read(&path).unwrap(), b"new contents");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o751
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_terminal_symlinks_at_prepare_and_commit() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let victim = directory.path().join("victim.txt");
        let path = directory.path().join("file.txt");
        fs::write(&victim, b"protected").unwrap();
        symlink(&victim, &path).unwrap();
        assert!(write_atomic(&path, b"overwrite").await.is_err());

        fs::remove_file(&path).unwrap();
        fs::write(&path, b"original").unwrap();
        let staged = StagedWrite::prepare(&path, b"overwrite", None).unwrap();
        fs::remove_file(&path).unwrap();
        symlink(&victim, &path).unwrap();
        let (error, published) = staged.commit(&path).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("ELOOP"));
        assert!(!published);
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(fs::read(&victim).unwrap(), b"protected");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }
}
