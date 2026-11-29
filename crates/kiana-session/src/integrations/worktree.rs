//! 主会话 worktree 的生命周期和 ownership 记录。

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};

use kiana_config::settings::integrations::GitWorktreeSettings;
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
            // 主会话显式创建的 worktree 独立于当前进程的生命周期。
            retained: true,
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
            if cancel.is_cancelled() {
                return Err(GitError::Cancelled);
            }
            self.write_ownership(&ownership)?;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            if let Err(cleanup) = self.rollback_create(&path, git_path).await {
                return Err(format!(
                    "{}; worktree cleanup failed: {cleanup}",
                    git_error(error)
                ));
            }
            return Err(git_error(error));
        }
        Ok(ownership)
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

    async fn rollback_create(&self, path: &Path, git_path: &str) -> Result<(), String> {
        let rollback = CancellationToken::new();
        let args = ["worktree", "remove", "--force", "--", git_path];
        let remove = self.git.run(&self.repository, &args, 4096, &rollback);
        let removed = tokio::time::timeout(CLEANUP_TIMEOUT, remove)
            .await
            .is_ok_and(|result| result.is_ok_and(|output| output.success()));
        if removed {
            return Ok(());
        }
        if ensure_directories(path, false).map_err(fs_error)? {
            fs::remove_dir_all(path).map_err(fs_error)?;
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
