use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::{SandboxError, SpawnOptions};

/// A temporary directory shared across launches by one sandbox manager.
#[derive(Default)]
pub(crate) struct SessionScratch {
    directory: Mutex<Option<ScratchDirectory>>,
}

impl SessionScratch {
    pub(crate) fn path(&self) -> Result<PathBuf, SandboxError> {
        let mut directory = self
            .directory
            .lock()
            .map_err(|_| SandboxError::Spawn(io::Error::other("Seatbelt scratch lock poisoned")))?;
        if let Some(existing) = directory.as_ref() {
            return Ok(existing.0.clone());
        }
        let scratch = ScratchDirectory::create().map_err(SandboxError::Spawn)?;
        let path = scratch.0.clone();
        *directory = Some(scratch);
        Ok(path)
    }
}

struct ScratchDirectory(PathBuf);

impl ScratchDirectory {
    fn create() -> io::Result<Self> {
        let mut template = b"/private/tmp/.kiana-sandbox-XXXXXX\0".to_vec();
        // SAFETY: writable buffer holds a NUL-terminated template with six trailing Xs.
        let created = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        if created.is_null() {
            return Err(io::Error::last_os_error());
        }
        template.pop();
        Ok(Self(PathBuf::from(OsString::from_vec(template))))
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn set_scratch_environment(options: &mut SpawnOptions, path: &Path) {
    let env = options
        .env
        .get_or_insert_with(|| std::env::vars_os().collect());
    let temp_variables = ["TMPDIR", "TMP", "TEMP"].map(OsStr::new);
    env.retain(|(key, _)| !temp_variables.contains(&key.as_os_str()));
    env.extend(temp_variables.map(|key| (key.to_owned(), path.as_os_str().to_owned())));
}
