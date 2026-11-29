//! 解析并展示主会话 worktree 命令。

use std::path::Path;

use kiana_config::settings::integrations::GitWorktreeSettings;
use tokio_util::sync::CancellationToken;

use super::IntegrationCommandOutcome;
use crate::integrations::git::GitRunner;
use crate::integrations::worktree::{ManagedWorktrees, WorktreeStatus, validate_worktree_name};

const USAGE: &str = "Usage: /worktree <create [name]|list|remove <name> [--force]>";

pub async fn execute(
    cwd: &Path,
    args: &[&str],
    git: &dyn GitRunner,
    settings: &GitWorktreeSettings,
    written_at_ms: u64,
    cancel: &CancellationToken,
) -> IntegrationCommandOutcome {
    IntegrationCommandOutcome::from_output(
        run(cwd, args, git, settings, written_at_ms, cancel).await,
    )
}

async fn run(
    cwd: &Path,
    args: &[&str],
    git: &dyn GitRunner,
    settings: &GitWorktreeSettings,
    written_at_ms: u64,
    cancel: &CancellationToken,
) -> Result<String, String> {
    match args {
        ["create", name] | ["remove", name] | ["remove", name, "--force"] => {
            validate_worktree_name(name)?
        }
        ["create"] | ["list"] => {}
        _ => return Err(USAGE.to_owned()),
    }
    let manager = ManagedWorktrees::open(cwd, git, settings)?;
    match args {
        ["create"] | ["create", _] => {
            let record = manager
                .create(args.get(1).copied(), written_at_ms, cancel)
                .await?;
            Ok(format!(
                "Created worktree {} (branch: {}) at {}",
                record.id,
                record.branch.as_deref().unwrap_or_default(),
                record.workspace_root.display()
            ))
        }
        ["list"] => {
            let entries = manager.list(cancel).await?;
            if entries.is_empty() {
                return Ok("No managed worktrees".to_owned());
            }
            Ok(entries
                .into_iter()
                .map(|entry| {
                    let record = entry.ownership;
                    let status = match entry.status {
                        WorktreeStatus::Clean => "dirty: no",
                        WorktreeStatus::Dirty => "dirty: yes",
                        WorktreeStatus::Missing => "missing",
                    };
                    format!(
                        "{}  {}  {}  {status}",
                        record.id,
                        record.branch.unwrap_or_default(),
                        record.workspace_root.display()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        ["remove", name] | ["remove", name, "--force"] => {
            manager.remove(name, args.len() == 3, cancel).await?;
            Ok(format!("Removed worktree {name} (branch kept)"))
        }
        _ => unreachable!("arguments validated"),
    }
}
