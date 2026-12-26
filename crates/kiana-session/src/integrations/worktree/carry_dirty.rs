//! `carry_dirty` 的补丁、未跟踪文件复制与子模块边界检查。

use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use tokio_util::sync::CancellationToken;

use super::{ManagedWorktrees, ensure_directories};
use crate::integrations::git::{GIT_OUTPUT_LIMIT_BYTES, GitError};

impl ManagedWorktrees<'_> {
    pub(super) async fn carry_dirty(
        &self,
        destination: &Path,
        head: &str,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        const CARRY_LIMIT: usize = GIT_OUTPUT_LIMIT_BYTES;
        self.ensure_no_dirty_submodules(CARRY_LIMIT, cancel).await?;
        let patch = tempfile::NamedTempFile::new()?;
        let patch_path = patch
            .path()
            .to_str()
            .ok_or_else(|| io::Error::other("Invalid patch path"))?;
        let patch_output = format!("--output={patch_path}");
        for staged in [true, false] {
            let mut diff = vec![
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "diff",
                "--binary",
                "--full-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--ignore-submodules=none",
                &patch_output,
            ];
            if staged {
                diff.extend(["--cached", head]);
            }
            diff.push("--");
            self.git
                .run(&self.source, &diff, 4096, cancel)
                .await?
                .checked()?;
            if fs::metadata(patch.path())?.len() == 0 {
                continue;
            }
            let mut apply = vec!["apply", "--whitespace=nowarn"];
            if staged {
                apply.push("--index");
            }
            apply.extend(["--", patch_path]);
            self.git
                .run(destination, &apply, 4096, cancel)
                .await?
                .checked()?;
        }
        self.copy_untracked_files(destination, CARRY_LIMIT, cancel)
            .await?;
        Ok(())
    }

    async fn copy_untracked_files(
        &self,
        destination: &Path,
        limit: usize,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        let files = self
            .git
            .run(
                &self.source,
                &["ls-files", "--others", "--exclude-standard", "-z"],
                limit,
                cancel,
            )
            .await?
            .checked()?;
        if files.truncated {
            return Err(io::Error::other("Untracked worktree paths exceed the carry limit").into());
        }
        for entry in files
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            if cancel.is_cancelled() {
                return Err(GitError::Cancelled);
            }
            #[cfg(unix)]
            let relative = {
                use std::os::unix::ffi::OsStrExt as _;
                Path::new(std::ffi::OsStr::from_bytes(entry))
            };
            #[cfg(not(unix))]
            let relative = Path::new(std::str::from_utf8(entry).map_err(io::Error::other)?);
            if relative
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
            {
                return Err(io::Error::other("Invalid untracked worktree path").into());
            }
            let source = self.source.join(relative);
            if source.starts_with(&self.root) || source.starts_with(&self.state) {
                continue;
            }
            if relative
                .components()
                .any(|component| matches!(component, Component::Normal(part) if part.eq_ignore_ascii_case(".git")))
            {
                return Err(io::Error::other("Invalid untracked Git metadata path").into());
            }
            let target = destination.join(relative);
            if let Some(parent) = source.parent() {
                ensure_directories(parent, false)?;
            }
            if let Some(parent) = target.parent() {
                ensure_directories(parent, true)?;
            }
            let metadata = source.symlink_metadata()?;
            if metadata.is_file() {
                let mut options = fs::OpenOptions::new();
                options.read(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt as _;
                    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
                }
                let mut input = options.open(&source)?;
                if !input.metadata()?.is_file() {
                    return Err(io::Error::other("Untracked path changed during carry").into());
                }
                let mut output = File::create_new(&target)?;
                io::copy(&mut input, &mut output)?;
                output.set_permissions(metadata.permissions())?;
            } else if metadata.is_symlink() {
                let link = fs::read_link(source)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(link, target)?;
                #[cfg(windows)]
                std::os::windows::fs::symlink_file(link, target)?;
                #[cfg(not(any(unix, windows)))]
                return Err(
                    io::Error::other("Cannot carry symbolic links on this platform").into(),
                );
            } else {
                return Err(io::Error::other("Cannot carry a non-regular untracked file").into());
            }
        }
        Ok(())
    }

    async fn ensure_no_dirty_submodules(
        &self,
        limit: usize,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        let entries = self
            .git
            .run(&self.source, &["ls-files", "--stage", "-z"], limit, cancel)
            .await?
            .checked()?;
        if entries.truncated {
            return Err(GitError::InvalidOutput("ls-files"));
        }
        for entry in entries
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
                return Err(GitError::InvalidOutput("ls-files"));
            };
            let (header, path) = (&entry[..tab], &entry[tab + 1..]);
            if !header.starts_with(b"160000 ") {
                continue;
            }
            let relative = decode_relative(path)?;
            if relative.as_os_str().is_empty()
                || relative
                    .components()
                    .any(|component| !matches!(component, Component::Normal(_)))
            {
                return Err(GitError::InvalidOutput("ls-files"));
            }
            let sub_root = self.source.join(&relative);
            // 未初始化（目录不存在或没有 .git）的子模块没有本地工作区改动可携带；
            // 同时避免 status 向上冒泡读到父仓库。
            let initialized = sub_root.join(".git").symlink_metadata().is_ok()
                && sub_root
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_dir());
            if !initialized {
                continue;
            }
            if cancel.is_cancelled() {
                return Err(GitError::Cancelled);
            }
            let status = self
                .git
                .run(
                    &sub_root,
                    &[
                        "-c",
                        "core.fsmonitor=false",
                        "status",
                        "--porcelain=v1",
                        "--untracked-files=all",
                        "--ignore-submodules=none",
                    ],
                    limit,
                    cancel,
                )
                .await?
                .checked()?;
            if status.truncated {
                return Err(GitError::InvalidOutput("status"));
            }
            if status.stdout.iter().any(|byte| !byte.is_ascii_whitespace()) {
                let shown = relative.to_string_lossy().replace('\\', "/");
                return Err(GitError::SubmoduleDirty(format!(
                    "Cannot carry dirty changes: submodule '{shown}' has uncommitted changes that --carry-dirty cannot copy. Commit or stash them inside '{shown}' first (or run without --carry-dirty), then retry."
                )));
            }
        }
        Ok(())
    }
}

fn decode_relative(bytes: &[u8]) -> Result<PathBuf, GitError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(bytes)
            .map(PathBuf::from)
            .map_err(|_| GitError::InvalidOutput("ls-files"))
    }
}
