//! 主会话 worktree 的生命周期和 ownership 记录。

mod carry_dirty;
mod ownership;

use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use kiana_config::settings::integrations::GitWorktreeSettings;
use kiana_config::trust::manager::ProjectTrustStore;
use tokio_util::sync::CancellationToken;

use super::commands::git_error;
use super::git::{GitError, GitRunner, detect_repository_identity};
use crate::subagent::isolation::{IsolationBackend, IsolationMode, WorkspaceOwnership};
use ownership::{read_ownership_at, write_ownership_at};

const CLEANUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeStatus {
    Clean,
    Dirty,
    Missing,
}

#[derive(Debug)]
pub struct WorktreeEntry {
    pub ownership: WorkspaceOwnership,
    pub status: WorktreeStatus,
}

#[derive(Debug, Clone, Copy)]
pub struct CreateWorktreeOptions {
    pub carry_dirty: bool,
    pub retained: bool,
}

impl Default for CreateWorktreeOptions {
    fn default() -> Self {
        Self {
            carry_dirty: false,
            retained: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SweepOptions {
    pub dry_run: bool,
    pub force: bool,
    pub now_ms: u64,
    pub stale_after_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepReason {
    Prunable,
    StaleOwner,
    LiveSession,
    Retained,
    Recent,
    Dirty,
    LockUnavailable,
    CorruptMetadata,
    RemovalFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SweepEntry {
    pub path: PathBuf,
    pub reason: SweepReason,
}

#[derive(Debug, Default)]
pub struct SweepReport {
    pub removed: Vec<SweepEntry>,
    pub would_remove: Vec<SweepEntry>,
    pub kept: Vec<SweepEntry>,
}

pub fn inherit_project_trust(
    store: &ProjectTrustStore,
    repository_root: &Path,
    worktree_path: &Path,
) -> Result<bool, String> {
    let root = repository_root.canonicalize().map_err(fs_error)?;
    let path = worktree_path.canonicalize().map_err(fs_error)?;
    let linked = detect_repository_identity(&path).map_err(|error| error.to_string())?;
    if !linked.is_some_and(|repo| {
        repo.is_linked_worktree && repo.checkout_root == path && repo.primary_root == root
    }) {
        return Err("Worktree does not belong to the parent repository".to_owned());
    }
    if store
        .get(git_path(&root)?)
        .map_err(|error| error.to_string())?
        != Some(true)
    {
        return Ok(false);
    }
    let target = git_path(&path)?;
    if store
        .get_entry(target)
        .map_err(|error| error.to_string())?
        .is_some_and(|entry| entry.path == target && !entry.decision)
    {
        return Ok(false);
    }
    // WP24-AC23：信任继承只读求值，不向 trust.json 为新 worktree 写入持久条目，
    // 防止后续撤销父仓库信任后 worktree 仍残留已信任状态。
    Ok(true)
}

pub struct ManagedWorktrees<'a> {
    git: &'a dyn GitRunner,
    source: PathBuf,
    repository: PathBuf,
    state: PathBuf,
    root: PathBuf,
    branch_prefix: &'a str,
}

pub fn validate_worktree_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "invalid worktree name {name:?}: expected a single segment matching [A-Za-z0-9._-] with length >=1 and <=64"
        ));
    }
    Ok(())
}

impl<'a> ManagedWorktrees<'a> {
    pub fn open(
        cwd: &Path,
        git: &'a dyn GitRunner,
        settings: &'a GitWorktreeSettings,
    ) -> Result<Self, String> {
        let repo = detect_repository_identity(cwd)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| GitError::NotARepository.to_string())?;
        let repository = repo.primary_root;
        let state = repository.join(".kiana/worktrees");
        let root = settings
            .root
            .as_deref()
            .map_or_else(|| state.clone(), |path| repository.join(path));
        if root
            .components()
            .any(|component| matches!(component, Component::ParentDir))
            || root.starts_with(state.join("ownership"))
        {
            return Err("invalid worktree root".to_owned());
        }
        Ok(Self {
            git,
            source: repo.checkout_root,
            repository,
            state,
            root,
            branch_prefix: &settings.branch_prefix,
        })
    }

    pub async fn create(
        &self,
        name: Option<&str>,
        created_at_ms: u64,
        cancel: &CancellationToken,
    ) -> Result<WorkspaceOwnership, String> {
        self.create_with_options(
            name,
            created_at_ms,
            CreateWorktreeOptions::default(),
            cancel,
        )
        .await
    }

    pub async fn create_with_options(
        &self,
        name: Option<&str>,
        created_at_ms: u64,
        options: CreateWorktreeOptions,
        cancel: &CancellationToken,
    ) -> Result<WorkspaceOwnership, String> {
        let generated;
        let name = match name {
            Some(name) => name,
            None => {
                let id = uuid::Uuid::new_v4().simple().to_string();
                generated = format!("wt-{}", &id[..6]);
                &generated
            }
        };
        validate_worktree_name(name)?;
        let output = self
            .git
            .run(
                &self.source,
                &["rev-parse", "--verify", "--quiet", "HEAD"],
                128,
                cancel,
            )
            .await
            .map_err(git_error)?;
        if output.exit_code == Some(1) {
            return Err("Cannot create a worktree with unborn HEAD".to_owned());
        }
        let output = output.checked().map_err(git_error)?;
        let head = String::from_utf8_lossy(&output.stdout);
        let head = head.trim();
        if output.truncated
            || !matches!(head.len(), 40 | 64)
            || !head.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("git rev-parse returned invalid HEAD".to_owned());
        }

        let branch = format!("{}{name}", self.branch_prefix);
        let refs = format!("refs/heads/{branch}");
        self.git
            .run(&self.repository, &["check-ref-format", &refs], 1024, cancel)
            .await
            .and_then(|output| output.checked())
            .map_err(git_error)?;

        self.preflight_carry_dirty(options.carry_dirty, cancel)
            .await?;
        let path = self.root.join(name);
        let ownership =
            self.ownership_for(name, &path, &branch, head, created_at_ms, options.retained);
        let _lock = self.lock_new_worktree(&ownership, cancel).await?;
        let git_path = git_path(&path)?;
        if cancel.is_cancelled() {
            return Err(git_error(GitError::Cancelled));
        }
        // 预留空目录，使失败后的清理仅作用于本次创建的目录。
        let create_path = path.clone();
        blocking_cancellable(cancel, move || {
            fs::create_dir(&create_path).map_err(fs_error)
        })
        .await?;
        let mut branch_created = false;
        let result: Result<(), String> = async {
            self.git
                .run(
                    &self.repository,
                    &["worktree", "add", "-b", &branch, "--", git_path, head],
                    4096,
                    cancel,
                )
                .await
                .map_err(git_error)?
                .checked()
                .map_err(git_error)?;
            branch_created = true;
            if options.carry_dirty {
                self.carry_dirty(&path, head, cancel)
                    .await
                    .map_err(git_error)?;
            }
            if cancel.is_cancelled() {
                return Err(git_error(GitError::Cancelled));
            }
            let state = self.state.clone();
            let record = ownership.clone();
            blocking_cancellable(cancel, move || {
                write_ownership_at(&state, &record).map_err(fs_error)
            })
            .await?;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            if let Err(cleanup) = self
                .rollback_create(
                    &path,
                    git_path,
                    branch_created.then_some((refs.as_str(), head)),
                )
                .await
            {
                return Err(format!("{error}; worktree cleanup failed: {cleanup}"));
            }
            return Err(error);
        }
        Ok(ownership)
    }

    fn ownership_for(
        &self,
        name: &str,
        path: &Path,
        branch: &str,
        head: &str,
        created_at_ms: u64,
        retained: bool,
    ) -> WorkspaceOwnership {
        WorkspaceOwnership {
            id: name.to_owned(),
            mode: IsolationMode::Worktree,
            backend: IsolationBackend::GitWorktree,
            original_root: self.repository.clone(),
            workspace_root: path.to_path_buf(),
            worktree_path: Some(path.to_path_buf()),
            state_dir: self.state.clone(),
            git_root: Some(self.repository.clone()),
            branch: Some(branch.to_owned()),
            head: Some(head.to_owned()),
            nested_repos: Vec::new(),
            created_at_ms,
            pid: Some(std::process::id()),
            process_start_token: crate::process_identity::current_process_start_token(),
            // 主会话显式创建的 worktree 独立于当前进程的生命周期。
            retained,
        }
    }

    async fn lock_new_worktree(
        &self,
        ownership: &WorkspaceOwnership,
        cancel: &CancellationToken,
    ) -> Result<File, String> {
        // 建目录、加锁和存在性检查都会碰磁盘，放到阻塞线程池，锁句柄随结果返回并持有到创建结束。
        let ownership_dir = self.state.join("ownership");
        let root = self.root.clone();
        let record_path = ownership.record_path();
        let check_path = ownership.workspace_root.clone();
        let name_owned = ownership.id.clone();
        blocking_cancellable(cancel, move || {
            ensure_directories(&ownership_dir, true).map_err(fs_error)?;
            let lock = lock_directory(&ownership_dir).map_err(fs_error)?;
            ensure_directories(&root, true).map_err(fs_error)?;
            if path_metadata(&record_path).map_err(fs_error)?.is_some()
                || path_metadata(&check_path).map_err(fs_error)?.is_some()
            {
                return Err(format!("worktree already exists: {name_owned}"));
            }
            Ok(lock)
        })
        .await
    }

    pub async fn list(&self, cancel: &CancellationToken) -> Result<Vec<WorktreeEntry>, String> {
        let directory = self.state.join("ownership");
        let scan_dir = directory.clone();
        let scan_cancel = cancel.clone();
        let records = blocking_cancellable(cancel, move || {
            if !ensure_directories(&scan_dir, false).map_err(fs_error)? {
                return Ok(None);
            }
            if scan_cancel.is_cancelled() {
                return Err(git_error(GitError::Cancelled));
            }
            let mut records = fs::read_dir(&scan_dir)
                .map_err(fs_error)?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<io::Result<Vec<_>>>()
                .map_err(fs_error)?;
            records.sort_unstable();
            Ok(Some(records))
        })
        .await?;
        let Some(records) = records else {
            return Ok(Vec::new());
        };
        let mut entries = Vec::new();
        for path in records {
            if cancel.is_cancelled() {
                return Err(git_error(GitError::Cancelled));
            }
            let Some(name) = path.file_stem().and_then(|name| name.to_str()).filter(|_| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            }) else {
                continue;
            };
            let state = self.state.clone();
            let repository = self.repository.clone();
            let root = self.root.clone();
            let name_owned = name.to_owned();
            let Some(ownership) = blocking_cancellable(cancel, move || {
                read_ownership_at(&state, &repository, &root, &name_owned)
            })
            .await?
            else {
                continue;
            };
            let status = self.status(&ownership.workspace_root, cancel).await?;
            entries.push(WorktreeEntry { ownership, status });
        }
        Ok(entries)
    }

    pub async fn remove(
        &self,
        name: &str,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        validate_worktree_name(name)?;
        let directory = self.state.join("ownership");
        let missing = || format!("worktree not found: {name}");
        let state = self.state.clone();
        let repository = self.repository.clone();
        let root = self.root.clone();
        let name_owned = name.to_owned();
        // 加锁、读记录和租约放在同一次阻塞调用里，锁与租约句柄随结果返回并持有到删除结束。
        let found = blocking_cancellable(cancel, move || {
            if !ensure_directories(&directory, false).map_err(fs_error)? {
                return Ok(None);
            }
            let lock = lock_directory(&directory).map_err(fs_error)?;
            let Some(ownership) = read_ownership_at(&state, &repository, &root, &name_owned)?
            else {
                return Ok(None);
            };
            let lease = lease(&ownership, true)?;
            Ok(Some((ownership, lock, lease)))
        })
        .await?;
        let Some((ownership, _lock, _lease)) = found else {
            return Err(missing());
        };
        self.remove_owned(&ownership, force, cancel).await
    }

    async fn remove_owned(
        &self,
        ownership: &WorkspaceOwnership,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let path = &ownership.workspace_root;
        let status = self.status(path, cancel).await?;
        if status == WorktreeStatus::Dirty && !force {
            return Err("worktree has uncommitted changes; use --force".to_owned());
        }
        let mut args = vec!["worktree", "remove"];
        if force || status == WorktreeStatus::Missing {
            args.push("--force");
        }
        args.extend(["--", git_path(path)?]);
        let output = self
            .git
            .run(&self.repository, &args, 4096, cancel)
            .await
            .map_err(git_error)?;
        if !(status == WorktreeStatus::Missing
            && !output.success()
            && !self.registered(path, cancel).await?)
        {
            output.checked().map_err(git_error)?;
        }
        let record_path = ownership.record_path();
        blocking_cancellable(cancel, move || match fs::remove_file(&record_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(fs_error(error)),
        })
        .await
    }

    /// 调用方提供会话和 Work 的完整活跃引用；读取失败时传入错误以保留所有候选项。
    pub async fn sweep_orphan_worktrees(
        &self,
        active_paths: Result<&[PathBuf], &str>,
        options: SweepOptions,
        cancel: &CancellationToken,
    ) -> Result<SweepReport, String> {
        let mut report = SweepReport::default();
        let directory = self.state.join("ownership");
        let scan_dir = directory.clone();
        let scan_cancel = cancel.clone();
        let scanned = blocking_cancellable(cancel, move || {
            if !ensure_directories(&scan_dir, false).map_err(fs_error)? {
                return Ok(None);
            }
            let lock = lock_directory(&scan_dir);
            if scan_cancel.is_cancelled() {
                return Err(git_error(GitError::Cancelled));
            }
            let mut records = fs::read_dir(&scan_dir)
                .map_err(fs_error)?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<io::Result<Vec<_>>>()
                .map_err(fs_error)?;
            records.sort_unstable();
            Ok(Some((records, lock)))
        })
        .await?;
        let Some((records, lock)) = scanned else {
            return Ok(report);
        };
        for record in records {
            if cancel.is_cancelled() {
                return Err(git_error(GitError::Cancelled));
            }
            if record
                .extension()
                .is_none_or(|extension| extension != "json")
            {
                continue;
            }
            let Some(name) = record.file_stem().and_then(|name| name.to_str()) else {
                report.kept.push(SweepEntry {
                    path: record,
                    reason: SweepReason::CorruptMetadata,
                });
                continue;
            };
            let path = self.root.join(name);
            let kept = |reason| SweepEntry {
                path: path.clone(),
                reason,
            };
            let (true, Ok(active)) = (lock.is_ok(), active_paths) else {
                report.kept.push(kept(SweepReason::LockUnavailable));
                continue;
            };
            let state = self.state.clone();
            let repository = self.repository.clone();
            let root = self.root.clone();
            let name_owned = name.to_owned();
            let ownership = blocking_cancellable(cancel, move || {
                Ok(read_ownership_at(&state, &repository, &root, &name_owned))
            })
            .await?;
            let Ok(Some(ownership)) = ownership else {
                report.kept.push(kept(SweepReason::CorruptMetadata));
                continue;
            };
            let lease_ownership = ownership.clone();
            let lease_result =
                blocking_cancellable(cancel, move || Ok(lease(&lease_ownership, true))).await?;
            let Ok(_lease) = lease_result else {
                report.kept.push(kept(SweepReason::LiveSession));
                continue;
            };
            let active_paths: Vec<PathBuf> = active.to_vec();
            let active_root = path.clone();
            let active_owned = blocking_cancellable(cancel, move || {
                Ok(active_paths.iter().any(|reference| {
                    reference.starts_with(&active_root)
                        || reference
                            .canonicalize()
                            .is_ok_and(|resolved| resolved.starts_with(&active_root))
                }))
            })
            .await?;
            let reason = if active_owned || ownership.owner_is_alive() {
                SweepReason::LiveSession
            } else {
                match self.status(&path, cancel).await {
                    Err(_) => SweepReason::CorruptMetadata,
                    Ok(WorktreeStatus::Missing) => SweepReason::Prunable,
                    Ok(_) if ownership.retained => SweepReason::Retained,
                    Ok(_)
                        if options.now_ms.saturating_sub(ownership.created_at_ms)
                            < options.stale_after_ms =>
                    {
                        SweepReason::Recent
                    }
                    Ok(WorktreeStatus::Dirty) if !options.force => SweepReason::Dirty,
                    Ok(_) => SweepReason::StaleOwner,
                }
            };
            if !matches!(reason, SweepReason::Prunable | SweepReason::StaleOwner) {
                report.kept.push(kept(reason));
            } else if options.dry_run {
                report.would_remove.push(kept(reason));
            } else if self
                .remove_owned(&ownership, options.force, cancel)
                .await
                .is_ok()
            {
                report.removed.push(kept(reason));
            } else {
                report.kept.push(kept(SweepReason::RemovalFailed));
            }
        }
        if cancel.is_cancelled() {
            return Err(git_error(GitError::Cancelled));
        }
        Ok(report)
    }

    async fn status(
        &self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<WorktreeStatus, String> {
        let status_path = path.to_path_buf();
        let exists = blocking_cancellable(cancel, move || {
            ensure_directories(&status_path, false).map_err(fs_error)
        })
        .await?;
        if !exists {
            return Ok(WorktreeStatus::Missing);
        }
        let output = self
            .git
            .run(
                path,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=all",
                    "--ignored=matching",
                ],
                4096,
                cancel,
            )
            .await
            .and_then(|output| output.checked())
            .map_err(git_error)?;
        if output.truncated || !output.stdout.iter().all(u8::is_ascii_whitespace) {
            Ok(WorktreeStatus::Dirty)
        } else {
            Ok(WorktreeStatus::Clean)
        }
    }

    async fn registered(&self, path: &Path, cancel: &CancellationToken) -> Result<bool, String> {
        let path = git_path(path)?;
        let output = self
            .git
            .run(
                &self.repository,
                &["worktree", "list", "--porcelain"],
                super::git::GIT_OUTPUT_LIMIT_BYTES,
                cancel,
            )
            .await
            .and_then(|output| output.checked())
            .map_err(git_error)?;
        if output.truncated {
            return Err("git worktree list output exceeded the capture limit".to_owned());
        }
        Ok(output
            .stdout
            .split(|byte| *byte == b'\n')
            .any(|entry| entry.strip_prefix(b"worktree ") == Some(path.as_bytes())))
    }

    async fn rollback_create(
        &self,
        path: &Path,
        git_path: &str,
        created_branch: Option<(&str, &str)>,
    ) -> Result<(), String> {
        let rollback = CancellationToken::new();
        let args = ["worktree", "remove", "--force", "--", git_path];
        let remove = self.git.run(&self.repository, &args, 4096, &rollback);
        let removed = tokio::time::timeout(CLEANUP_TIMEOUT, remove)
            .await
            .is_ok_and(|result| result.is_ok_and(|output| output.success()));
        // 失败清理不能被调用方取消打断：去掉 `select!` 直接等待，确保半成品目录被删掉。
        if !removed {
            let cleanup_path = path.to_path_buf();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                if ensure_directories(&cleanup_path, false).map_err(fs_error)? {
                    fs::remove_dir_all(&cleanup_path).map_err(fs_error)?;
                }
                Ok(())
            })
            .await
            .map_err(|error| format!("blocking task failed: {error}"))??;
        }
        if let Some((reference, head)) = created_branch {
            self.git
                .run(
                    &self.repository,
                    &["update-ref", "-d", reference, head],
                    4096,
                    &rollback,
                )
                .await
                .and_then(|output| output.checked())
                .map_err(git_error)?;
        }
        Ok(())
    }
}

/// 把同步磁盘操作放进阻塞线程池，并在等待期间响应取消。
///
/// `spawn_blocking` 一旦开始就不会因等待方被取消而停止；进入前与等待时检查 `cancel`，
/// 让调用方尽快返回 `Cancelled`，已经开始的那一步会在后台跑完。
async fn blocking_cancellable<T, F>(cancel: &CancellationToken, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    if cancel.is_cancelled() {
        return Err(git_error(GitError::Cancelled));
    }
    let handle = tokio::task::spawn_blocking(work);
    let joined = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(git_error(GitError::Cancelled)),
        joined = handle => joined,
    };
    joined.map_err(|error| format!("blocking task failed: {error}"))?
}

fn git_path(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("invalid UTF-8 worktree path: {}", path.display()))
}

fn fs_error(error: io::Error) -> String {
    error.to_string()
}

fn path_metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(io::Error::other(format!("{} is a symlink", path.display())))
        }
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn ensure_directories(path: &Path, create: bool) -> io::Result<bool> {
    let parents: Vec<_> = path.ancestors().collect();
    for directory in parents.into_iter().rev() {
        match path_metadata(directory)? {
            Some(metadata) if metadata.is_dir() => {}
            Some(_) => {
                return Err(io::Error::other(format!(
                    "{} is not a directory",
                    directory.display()
                )));
            }
            None if create => match fs::create_dir(directory) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && path_metadata(directory)?.is_some_and(|metadata| metadata.is_dir()) => {}
                Err(error) => return Err(error),
            },
            None => return Ok(false),
        }
    }
    Ok(true)
}

fn lock_directory(path: &Path) -> io::Result<File> {
    crate::durable_store::try_lock_directory(path)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "worktree ownership is locked"))
}

pub fn lease(entry: &WorkspaceOwnership, exclusive: bool) -> Result<File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    options.write(exclusive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let path = entry.record_path();
    let file = options.open(&path).map_err(|error| error.to_string())?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Invalid worktree ownership file".to_owned());
    }
    let result = if exclusive {
        file.try_lock()
    } else {
        file.try_lock_shared()
    };
    result.map_err(|error| {
        let error = io::Error::from(error);
        if error.kind() == io::ErrorKind::WouldBlock {
            "worktree is used by a live session".to_owned()
        } else {
            format!("Could not lock worktree ownership: {error}")
        }
    })?;
    // A removal can unlink the opened record before try_lock succeeds.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let held = file.metadata().map_err(fs_error)?;
        let current = fs::symlink_metadata(&path).map_err(fs_error)?;
        if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
            return Err("worktree ownership changed during entry".into());
        }
    }
    Ok(file)
}
