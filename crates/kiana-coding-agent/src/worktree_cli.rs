//! 主会话工作树命令及启动入口。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::{GitWorktreeSettings, SettingsManager, SettingsManagerCreateOptions};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_core::config::get_agent_dir;
use kiana_session::integrations::{
    git::{
        GIT_OUTPUT_LIMIT_BYTES, GitError, GitRunner, RepositoryIdentity, SystemGitRunner,
        detect_repository_identity,
    },
    worktree::{
        CreateWorktreeOptions, ManagedWorktrees, SweepEntry, SweepOptions, SweepReason,
        WorktreeStatus, inherit_project_trust, lease, validate_worktree_name,
    },
};
use kiana_session::subagent::isolation::WorkspaceOwnership;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::cli::setup::Output;

const HELP: &str = "Usage: kiana worktree <command>

  create [name] [--carry-dirty] [--json]
  list [--json]
  remove <name> [--force] [--delete-branch] [--json]
  sweep [--dry-run] [--force] [--json]";

pub(crate) fn slug(name: &str) -> Result<String, String> {
    let invalid = || {
        "Invalid worktree name; use --worktree=<name> with a single name of up to 64 characters"
            .to_owned()
    };
    if name.len() > 64
        || name.starts_with('.')
        || name.contains("..")
        || name.contains(['/', '\\', '\0'])
    {
        return Err(invalid());
    }
    let mut slug = String::new();
    for ch in name.bytes() {
        if ch.is_ascii_alphanumeric() {
            slug.push(char::from(ch.to_ascii_lowercase()));
        } else if matches!(ch, b'.' | b'_') {
            slug.push(char::from(ch));
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches(['-', '.']);
    validate_worktree_name(slug).map_err(|_| invalid())?;
    if slug.ends_with(".lock") || slug.starts_with('.') {
        return Err(invalid());
    }
    Ok(slug.to_owned())
}

pub(crate) struct RestoreDirectory(pub PathBuf, pub File);

impl Drop for RestoreDirectory {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
        let _ = self.1.unlock();
    }
}

fn repository(cwd: &Path) -> Result<RepositoryIdentity, String> {
    detect_repository_identity(cwd)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "not_a_git_repo: Not a git repository".to_owned())
}

fn configuration(
    repo: &RepositoryIdentity,
    agent_dir: &Path,
    no_config: bool,
) -> Result<GitWorktreeSettings, String> {
    let root = repo.primary_root.to_string_lossy();
    let agent_dir = agent_dir.to_string_lossy();
    let trusted = !no_config
        && ProjectTrustStore::new(&agent_dir)
            .get(&root)
            .map_err(|error| error.to_string())?
            == Some(true);
    let settings = SettingsManager::create_with_policy_and_options(
        &root,
        &agent_dir,
        SettingsLoadPolicy {
            read_only: true,
            skip_user_project_local: no_config,
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(trusted),
        },
    );
    let mut worktree = settings.get_git_settings().worktree;
    if settings
        .resolved()
        .value()
        .pointer("/git/worktree/branchPrefix")
        .and_then(Value::as_str)
        .is_none()
    {
        worktree.branch_prefix = "kiana-worktree-".to_owned();
    }
    Ok(worktree)
}

pub(crate) async fn prepare_startup(
    cwd: &Path,
    name: &str,
    agent_dir: &Path,
    no_config: bool,
) -> Result<(PathBuf, bool, File), String> {
    let repo = repository(cwd)?;
    let settings = configuration(&repo, agent_dir, no_config)?;
    let git = SystemGitRunner::default();
    let cancel = CancellationToken::new();
    let trees = ManagedWorktrees::open(cwd, &git, &settings)?;
    let (entry, _) =
        create_or_select(&trees, (!name.is_empty()).then_some(name), false, &cancel).await?;
    let lease = lease(&entry, false)?;
    update_sidecar(&entry, now_ms())?;
    let store = ProjectTrustStore::new(&agent_dir.to_string_lossy());
    let trusted = !no_config
        && matches!(
            inherit_project_trust(&store, &repo.primary_root, &entry.workspace_root),
            Ok(true)
        );
    Ok((entry.workspace_root, trusted, lease))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn update_sidecar(entry: &WorkspaceOwnership, last_used_at_ms: u64) -> Result<(), String> {
    let checkout = repository(&entry.workspace_root)?;
    if checkout.checkout_root != entry.workspace_root
        || checkout.primary_root != entry.original_root
        || !checkout.is_linked_worktree
    {
        return Err("Worktree registration does not match its ownership".to_owned());
    }
    // Git 的管理目录随工作树移除，且 sidecar 不会让工作树变脏。
    let path = checkout.git_dir.join(".kiana-worktree.json");
    let data = json!({
        "version": 1, "name": entry.id, "branch": entry.branch,
        "createdAtMs": entry.created_at_ms, "lastUsedAtMs": last_used_at_ms,
    });
    write_atomic(
        &path,
        kiana_json::js_object::stringify(&data).as_bytes(),
        AtomicWriteMode::Private,
    )
    .map_err(|error| format!("Could not write worktree metadata: {error}"))
}

fn ignore_worktree_state(directory: &Path) -> io::Result<()> {
    // 工作树登记和嵌套检出都在此目录内，避免污染父仓库的 Git 状态。
    let path = directory.join(".gitignore");
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            if let Err(error) = file.write_all(b"*\n").and_then(|()| file.sync_all()) {
                drop(file);
                let _ = fs::remove_file(path);
                return Err(error);
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

async fn create_or_select(
    trees: &ManagedWorktrees<'_>,
    name: Option<&str>,
    carry_dirty: bool,
    cancel: &CancellationToken,
) -> Result<(WorkspaceOwnership, bool), String> {
    if let Some(name) = name
        && let Some(entry) = trees
            .list(cancel)
            .await?
            .into_iter()
            .find(|entry| entry.ownership.id == name)
    {
        if entry.status == WorktreeStatus::Missing {
            return Err(format!("worktree is missing: {name}; run worktree sweep"));
        }
        if carry_dirty {
            return Err("Cannot carry changes into an existing worktree".to_owned());
        }
        let _lease = lease(&entry.ownership, false)?;
        let target = repository(&entry.ownership.workspace_root)?;
        if target.checkout_root != entry.ownership.workspace_root
            || target.primary_root != entry.ownership.original_root
        {
            return Err(format!(
                "worktree registration does not match ownership: {name}"
            ));
        }
        return Ok((entry.ownership, false));
    }
    let entry = trees
        .create_with_options(
            name,
            now_ms(),
            CreateWorktreeOptions {
                carry_dirty,
                retained: false,
            },
            cancel,
        )
        .await?;
    let git = SystemGitRunner::default();
    let initialize = {
        let _lease = lease(&entry, true);
        _lease.and_then(|_guard| {
            update_sidecar(&entry, entry.created_at_ms)?;
            ignore_worktree_state(&entry.state_dir).map_err(|error| error.to_string())
        })
    };
    if let Err(error) = initialize {
        let rollback = CancellationToken::new();
        let cleanup = async {
            trees.remove(&entry.id, true, &rollback).await?;
            if let (Some(branch), Some(head)) = (&entry.branch, &entry.head) {
                git_bytes(
                    &git,
                    &entry.original_root,
                    &["update-ref", "-d", &format!("refs/heads/{branch}"), head],
                    &rollback,
                )
                .await?;
            }
            Ok::<(), String>(())
        }
        .await;
        return Err(match cleanup {
            Ok(()) => error,
            Err(cleanup) => format!("{error}; rollback failed: {cleanup}"),
        });
    }
    Ok((entry, true))
}

async fn git_bytes(
    git: &SystemGitRunner,
    cwd: &Path,
    args: &[&str],
    cancel: &CancellationToken,
) -> Result<Vec<u8>, String> {
    let result = git
        .run(cwd, args, GIT_OUTPUT_LIMIT_BYTES, cancel)
        .await
        .map_err(|error| error.to_string())?;
    if !result.success() {
        return Err(GitError::CommandFailed {
            exit_code: result.exit_code,
            stderr: String::from_utf8_lossy(&result.stderr).trim().to_owned(),
        }
        .to_string());
    }
    if result.truncated {
        return Err("Git output exceeded the capture limit".to_owned());
    }
    Ok(result.stdout)
}

async fn delete_branch(
    root: &Path,
    entry: &WorkspaceOwnership,
    git: &SystemGitRunner,
    cancel: &CancellationToken,
) -> Result<(), String> {
    if let Some(branch) = &entry.branch {
        git_bytes(git, root, &["branch", "-D", "--", branch], cancel).await?;
    }
    Ok(())
}

fn describe(entry: &WorkspaceOwnership, status: WorktreeStatus) -> Value {
    json!({
        "name": entry.id,
        "path": relative_path(entry),
        "branch": entry.branch,
        "dirty": status == WorktreeStatus::Dirty,
        "createdAtMs": entry.created_at_ms,
        "ageMs": now_ms().saturating_sub(entry.created_at_ms),
        "sessionId": null,
        "orphan": status == WorktreeStatus::Missing,
    })
}

fn relative_to_root(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).map_or_else(
        |_| crate::work_cli::path_label(path),
        |relative| relative.to_string_lossy().into_owned(),
    )
}

fn sweep_reason_label(reason: SweepReason) -> &'static str {
    match reason {
        SweepReason::Prunable => "prunable",
        SweepReason::StaleOwner => "stale_owner",
        SweepReason::LiveSession => "live_session",
        SweepReason::Retained => "retained",
        SweepReason::Recent => "recent",
        SweepReason::Dirty => "dirty",
        SweepReason::LockUnavailable => "lock_unavailable",
        SweepReason::CorruptMetadata => "corrupt_metadata",
        SweepReason::RemovalFailed => "removal_failed",
    }
}

fn describe_sweep_entries(root: &Path, entries: &[SweepEntry]) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| {
            let name = entry
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            json!({
                "name": name,
                "path": relative_to_root(root, &entry.path),
                "reason": sweep_reason_label(entry.reason),
            })
        })
        .collect()
}

fn relative_path(entry: &WorkspaceOwnership) -> String {
    relative_to_root(&entry.original_root, &entry.workspace_root)
}

pub(crate) async fn run(args: &[String], no_config: bool, output: &Output) -> i32 {
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            return 1;
        }
    };
    run_at(args, no_config, output, &cwd, &get_agent_dir()).await
}

pub(crate) async fn run_at(
    args: &[String],
    no_config: bool,
    output: &Output,
    cwd: &Path,
    agent_dir: &Path,
) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        output.write_line_stdout(HELP);
        return 0;
    }
    match execute(args, no_config, cwd, agent_dir).await {
        Ok((result, json_output)) => {
            if json_output {
                output.write_line_stdout(&kiana_json::js_object::stringify(&result));
            } else if let Some(entries) = result["worktrees"].as_array() {
                if entries.is_empty() {
                    output.write_line_stdout("No managed worktrees.");
                }
                for entry in entries {
                    output.write_line_stdout(&format!(
                        "{}  {}{}",
                        entry["name"].as_str().unwrap_or_default(),
                        entry["path"].as_str().unwrap_or_default(),
                        if entry["dirty"] == true {
                            " (dirty)"
                        } else if entry["orphan"] == true {
                            " (missing)"
                        } else {
                            ""
                        }
                    ));
                }
            } else if let Some(path) = result["path"].as_str() {
                output.write_line_stdout(path);
            } else {
                output.write_line_stdout(&kiana_json::js_object::stringify_pretty(&result, 2));
            }
            0
        }
        Err((code, error)) => {
            if args.first().map(String::as_str) == Some("create")
                && args.iter().any(|arg| arg == "--json")
            {
                output.write_line_stdout(&kiana_json::js_object::stringify(&json!({
                    "created": false,
                    "carriedDirty": false,
                    "error": &error,
                })));
            }
            output.write_line_stderr(&format!("Error: {error}"));
            if code == 5 {
                output.write_line_stderr(HELP);
            }
            code
        }
    }
}

async fn execute(
    args: &[String],
    no_config: bool,
    cwd: &Path,
    agent_dir: &Path,
) -> Result<(Value, bool), (i32, String)> {
    let usage = |message: &str| (5, message.to_owned());
    let runtime = |message| (1, message);
    let (command, args) = args
        .split_first()
        .ok_or_else(|| usage("A worktree subcommand is required"))?;
    if !matches!(command.as_str(), "create" | "list" | "remove" | "sweep") {
        return Err(usage("Unknown worktree subcommand"));
    }
    let (mut name, mut json_output, mut force, mut carry, mut dry_run, mut branch) =
        (None, false, false, false, false, false);
    for arg in args {
        match arg.as_str() {
            "--json" => json_output = true,
            "--force" if matches!(command.as_str(), "remove" | "sweep") => force = true,
            "--dry-run" if command == "sweep" => dry_run = true,
            "--carry-dirty" if command == "create" => carry = true,
            "--delete-branch" if command == "remove" => branch = true,
            arg if !arg.starts_with('-')
                && name.is_none()
                && matches!(command.as_str(), "create" | "remove") =>
            {
                name = Some(slug(arg).map_err(|error| (5, error))?);
            }
            _ => return Err(usage(&format!("Unexpected argument: {arg}"))),
        }
    }
    if command == "remove" && name.is_none() {
        return Err(usage("A worktree name is required"));
    }
    let repo = repository(cwd).map_err(runtime)?;
    let settings = configuration(&repo, agent_dir, no_config).map_err(runtime)?;
    let git = SystemGitRunner::default();
    let trees = ManagedWorktrees::open(cwd, &git, &settings).map_err(runtime)?;
    let cancel = CancellationToken::new();
    if command == "create" {
        let (entry, created) = create_or_select(&trees, name.as_deref(), carry, &cancel)
            .await
            .map_err(runtime)?;
        return Ok((
            json!({"name": entry.id, "path": relative_path(&entry), "branch": entry.branch, "created": created, "carriedDirty": carry && created, "repoRoot": "."}),
            json_output,
        ));
    }
    let result = match command.as_str() {
        "list" => {
            let entries = trees.list(&cancel).await.map_err(runtime)?;
            json!({"worktrees": entries.iter().map(|entry| describe(&entry.ownership, entry.status)).collect::<Vec<_>>()})
        }
        "remove" => {
            let entries = trees.list(&cancel).await.map_err(runtime)?;
            let entry = entries
                .into_iter()
                .find(|entry| Some(&entry.ownership.id) == name.as_ref())
                .ok_or_else(|| (4, "Worktree not found".to_owned()))?;
            trees
                .remove(&entry.ownership.id, force, &cancel)
                .await
                .map_err(runtime)?;
            if branch {
                delete_branch(&repo.primary_root, &entry.ownership, &git, &cancel)
                    .await
                    .map_err(runtime)?;
            }
            json!({"removed": entry.ownership.id, "path": relative_path(&entry.ownership)})
        }
        "sweep" => {
            let report = trees
                .sweep_orphan_worktrees(
                    Ok(&[]),
                    SweepOptions {
                        dry_run,
                        force,
                        now_ms: now_ms(),
                        stale_after_ms: 30 * 24 * 60 * 60 * 1000,
                    },
                    &cancel,
                )
                .await
                .map_err(runtime)?;
            json!({
                "dryRun": dry_run,
                "removed": describe_sweep_entries(&repo.primary_root, &report.removed),
                "wouldRemove": describe_sweep_entries(&repo.primary_root, &report.would_remove),
                "kept": describe_sweep_entries(&repo.primary_root, &report.kept),
            })
        }
        _ => unreachable!(),
    };
    Ok((result, json_output))
}
