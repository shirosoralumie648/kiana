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
            // 只 stat 本次新建的本地临时补丁文件，不遍历目录；放在主线程上不会慢。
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
        // 逐个复制未跟踪文件可能很慢，整段放进阻塞线程池；闭包内每轮检查取消。
        let source = self.source.clone();
        let root = self.root.clone();
        let state = self.state.clone();
        let destination = destination.to_path_buf();
        let entries = files.stdout;
        let cancel_owned = cancel.clone();
        let handle = tokio::task::spawn_blocking(move || {
            copy_untracked_entries(
                &source,
                &root,
                &state,
                &destination,
                &entries,
                &cancel_owned,
            )
        });
        let joined = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(GitError::Cancelled),
            joined = handle => joined,
        };
        joined.map_err(|error| GitError::Io(io::Error::other(error.to_string())))??;
        Ok(())
    }

    pub(super) async fn preflight_carry_dirty(
        &self,
        carry_dirty: bool,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        if !carry_dirty {
            return Ok(());
        }
        // 只读预检放在创建目录和 worktree 之前，拒绝时不在源仓库留下 .kiana。
        self.ensure_no_dirty_submodules(GIT_OUTPUT_LIMIT_BYTES, cancel)
            .await
            .map_err(crate::integrations::commands::git_error)
    }

    async fn ensure_no_dirty_submodules(
        &self,
        limit: usize,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        let mut scanner = GitlinkScanner::default();
        self.git
            .run_stream(
                &self.source,
                &["ls-files", "--stage", "-z"],
                &mut |chunk: &[u8]| -> Result<(), GitError> { scanner.push(chunk) },
                cancel,
            )
            .await?;
        for relative in scanner.finish()? {
            let sub_root = self.source.join(&relative);
            // 未初始化（目录不存在或没有 .git）的子模块没有本地工作区改动可携带；
            // 同时避免 status 向上冒泡读到父仓库。
            // 每个子模块只做两次小 stat，不遍历目录，留在主线程上不会明显卡顿。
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

/// 复制 `ls-files --others` 列出的未跟踪文件与符号链接（在阻塞线程池里执行）。
fn copy_untracked_entries(
    source_root: &Path,
    root: &Path,
    state: &Path,
    destination: &Path,
    entries: &[u8],
    cancel: &CancellationToken,
) -> Result<(), GitError> {
    for entry in entries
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
        let source = source_root.join(relative);
        if source.starts_with(root) || source.starts_with(state) {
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
            return Err(io::Error::other("Cannot carry symbolic links on this platform").into());
        } else {
            return Err(io::Error::other("Cannot carry a non-regular untracked file").into());
        }
    }
    Ok(())
}

const MAX_PENDING_ENTRY_BYTES: usize = 1024 * 1024;

#[derive(Default)]
struct GitlinkScanner {
    pending: Vec<u8>,
    paths: Vec<PathBuf>,
}

impl GitlinkScanner {
    fn push(&mut self, chunk: &[u8]) -> Result<(), GitError> {
        self.pending.extend_from_slice(chunk);
        let mut start = 0;
        while let Some(offset) = self.pending[start..].iter().position(|byte| *byte == 0) {
            let end = start + offset;
            if let Some(relative) = parse_gitlink_entry(&self.pending[start..end])? {
                self.paths.push(relative);
            }
            start = end + 1;
        }
        self.pending.drain(..start);
        if self.pending.len() > MAX_PENDING_ENTRY_BYTES {
            return Err(GitError::InvalidOutput("ls-files"));
        }
        Ok(())
    }

    fn finish(self) -> Result<Vec<PathBuf>, GitError> {
        if !self.pending.is_empty() {
            return Err(GitError::InvalidOutput("ls-files"));
        }
        Ok(self.paths)
    }
}

fn parse_gitlink_entry(entry: &[u8]) -> Result<Option<PathBuf>, GitError> {
    if entry.is_empty() {
        return Ok(None);
    }
    let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
        return Err(GitError::InvalidOutput("ls-files"));
    };
    let (header, path) = (&entry[..tab], &entry[tab + 1..]);
    if !header.starts_with(b"160000 ") {
        return Ok(None);
    }
    let relative = decode_relative(path)?;
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(GitError::InvalidOutput("ls-files"));
    }
    Ok(Some(relative))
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

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "0123456789012345678901234567890123456789";

    fn entry(mode: &str, path: &str) -> Vec<u8> {
        format!("{mode} {OID} 0\t{path}\0").into_bytes()
    }

    #[test]
    fn scanner_reassembles_records_split_across_any_chunk_boundary() {
        let mut stream = Vec::new();
        stream.extend(entry("100644", "ordinary file.txt"));
        stream.extend(entry("160000", "sub"));
        stream.extend(entry("100755", "script.sh"));
        stream.extend(entry("160000", "nested/dir/sub module"));
        stream.extend(entry("100644", "sub/inside.txt"));
        stream.extend(entry("160000", "子模块/目录"));
        stream.push(0);
        let expected = vec![
            PathBuf::from("sub"),
            PathBuf::from("nested/dir/sub module"),
            PathBuf::from("子模块/目录"),
        ];

        let mut byte_by_byte = GitlinkScanner::default();
        for byte in &stream {
            byte_by_byte.push(std::slice::from_ref(byte)).unwrap();
        }
        assert_eq!(byte_by_byte.finish().unwrap(), expected);

        let mut chunked = GitlinkScanner::default();
        let sizes = [1, 2, 7, 8191, 3, 4096, 13];
        let mut offset = 0;
        let mut turn = 0;
        while offset < stream.len() {
            let end = (offset + sizes[turn % sizes.len()]).min(stream.len());
            chunked.push(&stream[offset..end]).unwrap();
            chunked.push(&[]).unwrap();
            offset = end;
            turn += 1;
        }
        assert_eq!(chunked.finish().unwrap(), expected);
    }

    #[test]
    fn scanner_streams_past_capture_limit_and_keeps_gitlinks() {
        let mut record = Vec::new();
        for index in 0..1024 {
            record.extend(entry("100644", &format!("bulk/dir/file-{index:05}.txt")));
        }
        let mut scanner = GitlinkScanner::default();
        let mut streamed = 0usize;
        let feed = |scanner: &mut GitlinkScanner, bytes: &[u8]| -> usize {
            let mut fed = 0;
            for chunk in bytes.chunks(4096) {
                scanner.push(chunk).unwrap();
                assert!(scanner.pending.len() <= 128, "pending must stay bounded");
                fed += chunk.len();
            }
            fed
        };
        streamed += feed(&mut scanner, &entry("160000", "first-sub"));
        while streamed < GIT_OUTPUT_LIMIT_BYTES + 2 * 1024 * 1024 {
            streamed += feed(&mut scanner, &record);
        }
        streamed += feed(&mut scanner, &entry("160000", "late-sub"));
        assert!(streamed > GIT_OUTPUT_LIMIT_BYTES);
        assert_eq!(
            scanner.finish().unwrap(),
            vec![PathBuf::from("first-sub"), PathBuf::from("late-sub")]
        );
    }

    #[test]
    fn scanner_rejects_malformed_ls_files_output() {
        for malformed in [
            entry("160000", "../escape"),
            entry("160000", "/absolute"),
            entry("160000", ""),
            b"160000 missing-tab\0".to_vec(),
        ] {
            let mut scanner = GitlinkScanner::default();
            let err = scanner.push(&malformed).unwrap_err();
            assert!(matches!(err, GitError::InvalidOutput("ls-files")));
        }

        let mut unterminated = GitlinkScanner::default();
        unterminated.push(&entry("160000", "sub")).unwrap();
        unterminated.push(b"160000 partial").unwrap();
        assert!(matches!(
            unterminated.finish().unwrap_err(),
            GitError::InvalidOutput("ls-files")
        ));

        let mut oversized = GitlinkScanner::default();
        let oversized_bytes = vec![b'x'; MAX_PENDING_ENTRY_BYTES + 1];
        let err = oversized.push(&oversized_bytes).unwrap_err();
        assert!(matches!(err, GitError::InvalidOutput("ls-files")));
    }
}
