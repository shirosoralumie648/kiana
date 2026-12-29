//! Coordinates Git index locks, temporary indexes, and entry restoration.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{Directory, IdeError, Repository, git_conflict, git_failed, git_input, git_output};

pub(super) struct IndexLock {
    _directory: Directory,
    target: PathBuf,
    lock: PathBuf,
    file: File,
    scratch: ScratchIndexes,
    installed: bool,
}

struct ScratchIndexes(PathBuf);

impl Drop for ScratchIndexes {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl IndexLock {
    pub(super) fn acquire(repository: &Repository) -> Result<Self, IdeError> {
        let output =
            repository.run(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
        let target = Path::new(output_line(&output)?);
        let parent = target.parent().ok_or_else(git_failed)?.canonicalize()?;
        let basename = target.file_name().ok_or_else(git_failed)?;
        let directory = Directory::pin(&parent)?;
        let target = directory.path().join(basename);
        let mut lock_name = OsString::from(basename);
        lock_name.push(".lock");
        let lock = directory.path().join(lock_name);
        let scratch = parent.join(format!(".kiana-index-{}", uuid::Uuid::new_v4()));
        #[cfg(unix)]
        let mut builder = fs::DirBuilder::new();
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&scratch)?;
        let scratch = ScratchIndexes(scratch);
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&lock)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    git_conflict("The Git index is locked by another operation")
                } else {
                    error.into()
                }
            })?;
        Ok(Self {
            _directory: directory,
            target,
            lock,
            file,
            scratch,
            installed: false,
        })
    }

    pub(super) fn current(&self) -> Result<PathBuf, IdeError> {
        let copy = self.scratch.0.join("current");
        if let Some(mut original) = self.original()? {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&copy)?;
            io::copy(&mut original, &mut file)?;
        }
        Ok(copy)
    }

    pub(super) fn candidate(&self) -> PathBuf {
        self.scratch.0.join("candidate")
    }

    fn original(&self) -> Result<Option<File>, IdeError> {
        match self.target.symlink_metadata() {
            Ok(_) => Ok(Some(super::super::files::open_regular(&self.target)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn prepare(&mut self, index: &Path) -> Result<(), IdeError> {
        let mut index = super::super::files::open_regular(index)?;
        io::copy(&mut index, &mut self.file)?;
        if let Some(original) = self.original()? {
            self.file
                .set_permissions(original.metadata()?.permissions())?;
        }
        self.file.flush()?;
        self.file.sync_all()?;
        Ok(())
    }

    pub(super) fn install(mut self) -> Result<(), IdeError> {
        fs::rename(&self.lock, &self.target)?;
        self.installed = true;
        Ok(())
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        if !self.installed {
            let _ = fs::remove_file(&self.lock);
        }
    }
}

pub(super) fn index_command(repository: &Repository, path: &Path) -> Command {
    let mut command = repository.root_command();
    command.env("GIT_INDEX_FILE", path).args([
        "-c",
        "core.splitIndex=false",
        "-c",
        "index.sparse=false",
    ]);
    command
}

pub(super) fn entries(
    repository: &Repository,
    index: &Path,
    path: &str,
) -> Result<Vec<u8>, IdeError> {
    git_output(index_command(repository, index).args(["ls-files", "--stage", "-z", "--", path]))
}

pub(super) fn restore_entries(
    repository: &Repository,
    index: &Path,
    path: &str,
    entries: &[u8],
) -> Result<(), IdeError> {
    git_output(index_command(repository, index).args([
        "update-index",
        "--force-remove",
        "--",
        path,
    ]))?;
    if !entries.is_empty() {
        git_input(
            index_command(repository, index).args(["update-index", "-z", "--index-info"]),
            entries,
        )?;
    }
    Ok(())
}

pub(super) fn output_line(output: &[u8]) -> Result<&str, IdeError> {
    let text = std::str::from_utf8(output).map_err(|_| git_failed())?;
    Ok(text
        .strip_suffix('\n')
        .unwrap_or(text)
        .trim_end_matches('\r'))
}

pub(super) fn object_id(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}
