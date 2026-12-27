//! 会话开始时捕获的 Git 状态与模型提示文本。

use std::path::Path;

use kiana_config::settings::GitStatusContextSettings;
use tokio_util::sync::CancellationToken;

use super::{
    GIT_OUTPUT_LIMIT_BYTES, GitError, GitRunner, current_branch, default_branch,
    detect_repository_identity, git_user_name, recent_commits,
};

const SNAPSHOT_HEADER: &str = "This is the git status at the start of the conversation. Note that this status is a snapshot in time, and will not update during the conversation.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatusSnapshot {
    pub current_branch: Option<String>,
    pub default_branch: String,
    pub git_user: Option<String>,
    pub status: String,
    pub recent_commits: Vec<String>,
    pub truncated: bool,
}

pub async fn collect_git_status_snapshot(
    runner: &dyn GitRunner,
    cwd: &Path,
    settings: &GitStatusContextSettings,
    cancel: &CancellationToken,
) -> Result<Option<GitStatusSnapshot>, GitError> {
    if !settings.enabled || detect_repository_identity(cwd)?.is_none() {
        return Ok(None);
    }

    let (current_branch, default_branch, git_user, recent_commits, output) = tokio::try_join!(
        current_branch(runner, cwd, cancel),
        default_branch(runner, cwd, cancel),
        git_user_name(runner, cwd, cancel),
        recent_commits(runner, cwd, settings.recent_commits, cancel),
        runner.run(
            cwd,
            &[
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v1",
                "--untracked-files=normal",
                // 只报告当前目录下的改动，避免从仓库子目录读取工作区外的路径。
                "--",
                ".",
            ],
            GIT_OUTPUT_LIMIT_BYTES,
            cancel,
        ),
    )?;
    let output = output.checked()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (status, truncated) = limit_status(&text, output.truncated, settings);
    Ok(Some(GitStatusSnapshot {
        current_branch,
        default_branch,
        git_user,
        status,
        recent_commits,
        truncated,
    }))
}

fn limit_status(
    text: &str,
    output_truncated: bool,
    settings: &GitStatusContextSettings,
) -> (String, bool) {
    let text = text.trim_end_matches(['\r', '\n']);
    let (available, files_truncated) = if settings.max_dirty_files == 0 {
        ("", !text.is_empty() || output_truncated)
    } else if let Some((next_line, _)) = text.match_indices('\n').nth(settings.max_dirty_files - 1)
    {
        (&text[..next_line], true)
    } else {
        (text, false)
    };
    let character_end = available.char_indices().nth(settings.max_chars);
    let mut status = match character_end {
        Some((end, _)) => available[..end].to_owned(),
        None => available.to_owned(),
    };
    if character_end.is_some() {
        let limit = if settings.max_chars == 2_000 {
            "2k".to_owned()
        } else {
            settings.max_chars.to_string()
        };
        status.push_str(&format!(
            "\n... (truncated because it exceeds {limit} characters. If you need more information, run \"git status\" using bash)"
        ));
    } else if output_truncated && !files_truncated {
        status.push_str(
            "\n... (truncated at the Git output limit. If you need more information, run \"git status\" using bash)",
        );
    }
    if files_truncated {
        status.push_str(&format!(
            "\n... (truncated to {} files)",
            settings.max_dirty_files
        ));
    }
    if status.starts_with('\n') {
        status.remove(0);
    }
    (
        status,
        character_end.is_some() || files_truncated || output_truncated,
    )
}

pub fn format_git_status_prompt(snapshot: &GitStatusSnapshot) -> String {
    let mut sections = vec![
        SNAPSHOT_HEADER.to_owned(),
        format!(
            "Current branch: {}",
            snapshot.current_branch.as_deref().unwrap_or_default()
        ),
        format!(
            "Main branch (usually the base for PRs): {}",
            snapshot.default_branch
        ),
    ];
    if let Some(user) = &snapshot.git_user {
        sections.push(format!("Git user: {user}"));
    }
    let status = if snapshot.status.is_empty() {
        "(clean)"
    } else {
        &snapshot.status
    };
    sections.push(format!("Status:\n{status}"));
    sections.push(format!(
        "Recent commits:\n{}",
        snapshot.recent_commits.join("\n")
    ));
    sections.join("\n\n")
}

#[cfg(test)]
mod porcelain_tests {
    #[test]
    fn retains_unstaged_status_column() {
        let (status, truncated) = super::limit_status(" M tracked\r\n", false, &Default::default());
        assert_eq!(status, " M tracked");
        assert!(!truncated);
    }
}
