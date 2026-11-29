//! 通过 Git 管理目录和工作树的双向指针识别仓库。

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const MAX_POINTER_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepositoryIdentity {
    pub checkout_root: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    pub primary_root: PathBuf,
    pub relative_cwd: PathBuf,
    pub is_linked_worktree: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum GitRepoError {
    #[error("could not read Git repository path {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid Git repository metadata at {path}: {reason}")]
    InvalidMetadata { path: PathBuf, reason: &'static str },
}

impl GitRepoError {
    fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }

    fn invalid(path: &Path, reason: &'static str) -> Self {
        Self::InvalidMetadata {
            path: path.to_owned(),
            reason,
        }
    }
}

pub fn detect_repository_identity(cwd: &Path) -> Result<Option<RepositoryIdentity>, GitRepoError> {
    let cwd = canonicalize(cwd)?;
    if !cwd.is_dir() {
        return Ok(None);
    }

    for checkout_root in cwd.ancestors() {
        let entry = checkout_root.join(".git");
        let entry_type = match fs::symlink_metadata(&entry) {
            Ok(metadata) => metadata.file_type(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(GitRepoError::io(&entry, error)),
        };
        let (git_dir, common_dir, primary_root, is_linked_worktree) = if entry_type.is_dir() {
            match require_entry(&entry.join("HEAD"), false) {
                Err(GitRepoError::Io { source, .. })
                    if source.kind() == io::ErrorKind::NotFound =>
                {
                    // 缺少 HEAD 的占位目录不是 Git 仓库。
                    continue;
                }
                result => result?,
            }
            let commondir = entry.join("commondir");
            match fs::symlink_metadata(&commondir) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(GitRepoError::io(&commondir, error)),
                Ok(_) => {
                    return Err(GitRepoError::invalid(
                        &commondir,
                        "a primary checkout must use its own Git directory",
                    ));
                }
            }
            (entry.clone(), entry, checkout_root.to_owned(), false)
        } else if entry_type.is_file() {
            let (git_dir, common_dir, primary_root) = linked_worktree(&entry, checkout_root)?;
            require_entry(&git_dir.join("HEAD"), false)?;
            require_entry(&common_dir.join("HEAD"), false)?;
            (git_dir, common_dir, primary_root, true)
        } else {
            return Err(GitRepoError::invalid(
                &entry,
                ".git must be a directory or regular gitdir file",
            ));
        };
        return Ok(Some(RepositoryIdentity {
            checkout_root: checkout_root.to_owned(),
            git_dir,
            common_dir,
            primary_root,
            relative_cwd: cwd
                .strip_prefix(checkout_root)
                .expect("checkout root is an ancestor of cwd")
                .to_owned(),
            is_linked_worktree,
        }));
    }
    Ok(None)
}

fn linked_worktree(
    entry: &Path,
    checkout_root: &Path,
) -> Result<(PathBuf, PathBuf, PathBuf), GitRepoError> {
    let git_dir = read_pointer(entry, checkout_root, "gitdir: ")?;
    require_entry(&git_dir, true)?;

    let commondir_file = git_dir.join("commondir");
    let common_dir = read_pointer(&commondir_file, &git_dir, "")?;
    let primary_root = common_dir
        .parent()
        .filter(|root| root.join(".git") == common_dir)
        .ok_or_else(|| GitRepoError::invalid(&commondir_file, "expected a primary .git directory"))?
        .to_owned();
    require_entry(&common_dir, true)?;

    let worktrees_dir = common_dir.join("worktrees");
    require_entry(&worktrees_dir, true)?;
    if git_dir.parent() != Some(worktrees_dir.as_path()) {
        return Err(GitRepoError::invalid(
            entry,
            "gitdir is outside the registered worktrees directory",
        ));
    }
    let backlink = git_dir.join("gitdir");
    if read_pointer(&backlink, &git_dir, "")? != entry {
        return Err(GitRepoError::invalid(
            &backlink,
            "gitdir backlink does not point to this checkout",
        ));
    }
    Ok((git_dir, common_dir, primary_root))
}

fn canonicalize(path: &Path) -> Result<PathBuf, GitRepoError> {
    path.canonicalize()
        .map_err(|error| GitRepoError::io(path, error))
}

fn require_entry(path: &Path, directory: bool) -> Result<(), GitRepoError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| GitRepoError::io(path, error))?;
    if directory && metadata.is_dir() || !directory && metadata.is_file() {
        Ok(())
    } else {
        let expected = if directory {
            "expected a directory"
        } else {
            "expected a regular file"
        };
        Err(GitRepoError::invalid(path, expected))
    }
}

fn read_pointer(path: &Path, relative_to: &Path, prefix: &str) -> Result<PathBuf, GitRepoError> {
    require_entry(path, false)?;
    let mut contents = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_POINTER_BYTES + 1).read_to_end(&mut contents))
        .map_err(|error| GitRepoError::io(path, error))?;
    if contents.len() as u64 > MAX_POINTER_BYTES {
        return Err(GitRepoError::invalid(path, "Git path pointer is too large"));
    }
    let value = contents
        .strip_prefix(prefix.as_bytes())
        .map(|value| {
            value
                .strip_suffix(b"\r\n")
                .or_else(|| value.strip_suffix(b"\n"))
                .unwrap_or(value)
        })
        .filter(|value| !value.contains(&0) && !value.contains(&b'\n') && !value.contains(&b'\r'))
        .map(<[u8]>::trim_ascii)
        .filter(|value| !value.is_empty())
        .and_then(path_from_bytes)
        .ok_or_else(|| GitRepoError::invalid(path, "malformed Git path pointer"))?;
    canonicalize(&relative_to.join(value))
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Option<&Path> {
    use std::os::unix::ffi::OsStrExt;

    Some(Path::new(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Option<&Path> {
    std::str::from_utf8(bytes).ok().map(Path::new)
}
