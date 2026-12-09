//! 主会话 worktree 的生命周期和 ownership 记录。

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};

use kiana_config::settings::integrations::GitWorktreeSettings;
use kiana_config::trust::manager::ProjectTrustStore;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::commands::git_error;
use super::git::{GitError, GitRunner, detect_repository_identity};
use crate::subagent::isolation::{IsolationBackend, IsolationMode, WorkspaceOwnership};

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

        let ownership_dir = self.state.join("ownership");
        ensure_directories(&ownership_dir, true).map_err(fs_error)?;
        let _lock = lock_directory(&ownership_dir).map_err(fs_error)?;
        ensure_directories(&self.root, true).map_err(fs_error)?;
        let path = self.root.join(name);
        let ownership = WorkspaceOwnership {
            id: name.to_owned(),
            mode: IsolationMode::Worktree,
            backend: IsolationBackend::GitWorktree,
            original_root: self.repository.clone(),
            workspace_root: path.clone(),
            worktree_path: Some(path.clone()),
            state_dir: self.state.clone(),
            git_root: Some(self.repository.clone()),
            branch: Some(branch.clone()),
            head: Some(head.to_owned()),
            nested_repos: Vec::new(),
            created_at_ms,
            pid: Some(std::process::id()),
            process_start_token: crate::process_identity::current_process_start_token(),
            // 主会话显式创建的 worktree 独立于当前进程的生命周期。
            retained: options.retained,
        };
        if path_metadata(&ownership.record_path())
            .map_err(fs_error)?
            .is_some()
            || path_metadata(&path).map_err(fs_error)?.is_some()
        {
            return Err(format!("worktree already exists: {name}"));
        }
        let git_path = git_path(&path)?;
        if cancel.is_cancelled() {
            return Err(git_error(GitError::Cancelled));
        }
        // 预留空目录，使失败后的清理仅作用于本次创建的目录。
        fs::create_dir(&path).map_err(fs_error)?;
        let mut branch_created = false;
        let result = async {
            self.git
                .run(
                    &self.repository,
                    &["worktree", "add", "-b", &branch, "--", git_path, head],
                    4096,
                    cancel,
                )
                .await?
                .checked()?;
            branch_created = true;
            if options.carry_dirty {
                self.carry_dirty(&path, head, cancel).await?;
            }
            if cancel.is_cancelled() {
                return Err(GitError::Cancelled);
            }
            self.write_ownership(&ownership)?;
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
                return Err(format!(
                    "{}; worktree cleanup failed: {cleanup}",
                    git_error(error)
                ));
            }
            return Err(git_error(error));
        }
        Ok(ownership)
    }

    async fn carry_dirty(
        &self,
        destination: &Path,
        head: &str,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        const CARRY_LIMIT: usize = super::git::GIT_OUTPUT_LIMIT_BYTES;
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
        let files = self
            .git
            .run(
                &self.source,
                &["ls-files", "--others", "--exclude-standard", "-z"],
                CARRY_LIMIT,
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
            if relative.components().any(|component| matches!(component, Component::Normal(part) if part.eq_ignore_ascii_case(".git"))) {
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

    pub async fn list(&self, cancel: &CancellationToken) -> Result<Vec<WorktreeEntry>, String> {
        let directory = self.state.join("ownership");
        if !ensure_directories(&directory, false).map_err(fs_error)? {
            return Ok(Vec::new());
        }
        let mut records = fs::read_dir(directory)
            .map_err(fs_error)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(fs_error)?;
        records.sort_unstable();
        let mut entries = Vec::new();
        for path in records {
            let Some(name) = path.file_stem().and_then(|name| name.to_str()).filter(|_| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            }) else {
                continue;
            };
            let Some(ownership) = self.read_ownership(name)? else {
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
        if !ensure_directories(&directory, false).map_err(fs_error)? {
            return Err(missing());
        }
        let _lock = lock_directory(&directory).map_err(fs_error)?;
        let ownership = self.read_ownership(name)?.ok_or_else(missing)?;
        self.remove_owned(&ownership, force, cancel).await
    }

    async fn remove_owned(
        &self,
        ownership: &WorkspaceOwnership,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let _lease = lease(ownership, true)?;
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
        match fs::remove_file(ownership.record_path()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(fs_error(error)),
        }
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
        if !ensure_directories(&directory, false).map_err(fs_error)? {
            return Ok(report);
        }
        let lock = lock_directory(&directory);
        let mut records = fs::read_dir(&directory)
            .map_err(fs_error)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(fs_error)?;
        records.sort_unstable();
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
            let Ok(Some(ownership)) = self.read_ownership(name) else {
                report.kept.push(kept(SweepReason::CorruptMetadata));
                continue;
            };
            let reason = if active.iter().any(|reference| {
                reference.starts_with(&path)
                    || reference
                        .canonicalize()
                        .is_ok_and(|resolved| resolved.starts_with(&path))
            }) || ownership.owner_is_alive()
            {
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
        if !ensure_directories(path, false).map_err(fs_error)? {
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
        if !removed && ensure_directories(path, false).map_err(fs_error)? {
            fs::remove_dir_all(path).map_err(fs_error)?;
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

    fn read_ownership(&self, name: &str) -> Result<Option<WorkspaceOwnership>, String> {
        validate_worktree_name(name)?;
        let path = self.state.join("ownership").join(format!("{name}.json"));
        let Some(metadata) = path_metadata(&path).map_err(fs_error)? else {
            return Ok(None);
        };
        if !metadata.is_file() {
            return Err(format!(
                "invalid worktree ownership file: {}",
                path.display()
            ));
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&path).map_err(fs_error)?;
        let record: WorkspaceOwnership = serde_json::from_reader(io::BufReader::new(file))
            .map_err(|error| format!("invalid worktree ownership: {error}"))?;
        if record.id != name
            || record.mode != IsolationMode::Worktree
            || record.backend != IsolationBackend::GitWorktree
            || record.state_dir != self.state
            || record.original_root != self.repository
            || record.git_root.as_ref() != Some(&self.repository)
            || record.workspace_root != self.root.join(name)
            || record.worktree_path.as_ref() != Some(&record.workspace_root)
            || record.branch.as_deref().is_none_or(str::is_empty)
        {
            return Err(format!("invalid worktree ownership: {}", path.display()));
        }
        Ok(Some(record))
    }

    fn write_ownership(&self, record: &WorkspaceOwnership) -> io::Result<()> {
        let path = record.record_path();
        let directory = self.state.join("ownership");
        ensure_directories(&directory, false)?;
        let mut value = json!({
            "id": record.id,
            "mode": record.mode,
            "backend": record.backend,
            "originalRoot": record.original_root.to_string_lossy(),
            "workspaceRoot": record.workspace_root.to_string_lossy(),
            "worktreePath": record.worktree_path.as_deref().map(Path::to_string_lossy),
            "stateDir": record.state_dir.to_string_lossy(),
            "gitRoot": record.git_root.as_deref().map(Path::to_string_lossy),
            "branch": record.branch,
            "head": record.head,
            "nestedRepos": record.nested_repos,
            "createdAtMs": record.created_at_ms,
            "pid": record.pid,
            "retained": record.retained,
        });
        value = kiana_json::sort_js_keys(&kiana_json::normalize_numbers(value));
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(kiana_json::stringify(&value).as_bytes())?;
        temporary.as_file().sync_all()?;
        temporary.persist_noclobber(path)?;
        Ok(())
    }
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
    #[cfg(unix)]
    let file = File::open(path)?;
    #[cfg(not(unix))]
    let file = {
        let lock_path = path.join(".worktree.lock");
        path_metadata(&lock_path)?;
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?
    };
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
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
