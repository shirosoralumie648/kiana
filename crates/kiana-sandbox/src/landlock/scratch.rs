use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::{SandboxError, SpawnOptions};

/// The manager owns one private temporary directory for its session.
#[derive(Default)]
pub(crate) struct SessionScratch(Mutex<Option<ScratchDirectory>>);

impl SessionScratch {
    pub(crate) fn path(&self) -> Result<PathBuf, SandboxError> {
        let mut directory = self.0.lock().map_err(|_| {
            SandboxError::Landlock(io::Error::other("Landlock scratch lock poisoned"))
        })?;
        if let Some(existing) = directory.as_ref() {
            return Ok(existing.0.clone());
        }
        let scratch = ScratchDirectory::create().map_err(SandboxError::Landlock)?;
        let path = scratch.0.clone();
        *directory = Some(scratch);
        Ok(path)
    }
}

struct ScratchDirectory(PathBuf);

impl ScratchDirectory {
    fn create() -> io::Result<Self> {
        let base = scratch_base();
        if let Err(error) = DirBuilder::new().mode(0o700).create(&base)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        let metadata = fs::symlink_metadata(&base)?;
        if !metadata.is_dir()
            || metadata.uid() != effective_uid()
            || metadata.mode() & 0o777 != 0o700
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} must be a private directory owned by the current user",
                    base.display()
                ),
            ));
        }
        let mut template = CString::new(base.join("session-XXXXXX").as_os_str().as_bytes())
            .map_err(io::Error::other)?
            .into_bytes_with_nul();
        // SAFETY: writable template ends with six Xs and a NUL terminator.
        if unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        template.pop();
        let path = PathBuf::from(OsString::from_vec(template));
        let scratch = Self(path);
        fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o700))?;
        Ok(scratch)
    }
}

pub(super) fn scratch_base() -> PathBuf {
    PathBuf::from(format!("/tmp/.kiana-landlock-{}", effective_uid()))
}

fn effective_uid() -> libc::uid_t {
    // SAFETY: geteuid has no caller preconditions.
    unsafe { libc::geteuid() }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn set_scratch_environment(options: &mut SpawnOptions, path: &Path) {
    let environment = options
        .env
        .get_or_insert_with(|| std::env::vars_os().collect());
    let temporary_variables = ["TMPDIR", "TMP", "TEMP"].map(OsStr::new);
    environment.retain(|(key, _)| !temporary_variables.contains(&key.as_os_str()));
    environment
        .extend(temporary_variables.map(|key| (key.to_owned(), path.as_os_str().to_owned())));
}

pub(crate) fn launch_home(options: &SpawnOptions) -> Option<PathBuf> {
    let home = match &options.env {
        Some(environment) => environment
            .iter()
            .rfind(|(key, _)| key == "HOME")
            .map(|(_, value)| value.clone()),
        None => std::env::var_os("HOME"),
    }?;
    let home = PathBuf::from(home);
    (!home.as_os_str().is_empty()).then_some(home)
}
