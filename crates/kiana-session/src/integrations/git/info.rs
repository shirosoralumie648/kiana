//! 分支、提交及 Git 用户信息查询。

use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::{GIT_OUTPUT_LIMIT_BYTES, GitError, GitOutput, GitRunner};

pub async fn current_branch(
    runner: &dyn GitRunner,
    cwd: &Path,
    cancel: &CancellationToken,
) -> Result<Option<String>, GitError> {
    let output = run(runner, cwd, &["symbolic-ref", "--quiet", "HEAD"], cancel).await?;
    Ok(optional_text(output, "symbolic-ref")?
        .map(|name| name.strip_prefix("refs/heads/").unwrap_or(&name).to_owned()))
}

pub async fn default_branch(
    runner: &dyn GitRunner,
    cwd: &Path,
    cancel: &CancellationToken,
) -> Result<String, GitError> {
    for remote in ["origin", "upstream"] {
        let prefix = format!("refs/remotes/{remote}/");
        let reference = format!("{prefix}HEAD");
        let output = run(
            runner,
            cwd,
            &["symbolic-ref", "--quiet", &reference],
            cancel,
        )
        .await?;
        if let Some(name) = optional_text(output, "symbolic-ref")?
            && let Some(branch) = name
                .strip_prefix(&prefix)
                .filter(|branch| !branch.is_empty())
        {
            return Ok(branch.to_owned());
        }
    }
    for branch in ["main", "master"] {
        let reference = format!("refs/heads/{branch}");
        let output = run(
            runner,
            cwd,
            &["show-ref", "--verify", "--quiet", &reference],
            cancel,
        )
        .await?;
        if output.exit_code != Some(1) {
            output.checked()?;
            return Ok(branch.to_owned());
        }
    }
    Ok("main".to_owned())
}

pub async fn git_user_name(
    runner: &dyn GitRunner,
    cwd: &Path,
    cancel: &CancellationToken,
) -> Result<Option<String>, GitError> {
    let output = run(runner, cwd, &["config", "--get", "user.name"], cancel).await?;
    optional_text(output, "config")
}

pub async fn recent_commits(
    runner: &dyn GitRunner,
    cwd: &Path,
    count: usize,
    cancel: &CancellationToken,
) -> Result<Vec<String>, GitError> {
    if count == 0 {
        return Ok(Vec::new());
    }
    // Git 的 --max-count 参数使用有符号整数。
    let count = count.min(i32::MAX as usize).to_string();
    let output = run(
        runner,
        cwd,
        &[
            "log",
            "--no-color",
            "--no-decorate",
            "--oneline",
            "-n",
            &count,
            "--",
        ],
        cancel,
    )
    .await?;
    if !output.success() && !has_head(runner, cwd, cancel).await? {
        return Ok(Vec::new());
    }
    Ok(complete_text(output, "log")?
        .lines()
        .map(str::to_owned)
        .collect())
}

pub async fn merge_base_with_head(
    runner: &dyn GitRunner,
    cwd: &Path,
    base_ref: &str,
    cancel: &CancellationToken,
) -> Result<Option<String>, GitError> {
    let output = run(runner, cwd, &["merge-base", "--", "HEAD", base_ref], cancel).await?;
    optional_text(output, "merge-base")
}

pub(super) async fn has_head(
    runner: &dyn GitRunner,
    cwd: &Path,
    cancel: &CancellationToken,
) -> Result<bool, GitError> {
    let output = run(
        runner,
        cwd,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        cancel,
    )
    .await?;
    if output.exit_code == Some(1) {
        Ok(false)
    } else {
        output.checked().map(|_| true)
    }
}

async fn run(
    runner: &dyn GitRunner,
    cwd: &Path,
    args: &[&str],
    cancel: &CancellationToken,
) -> Result<GitOutput, GitError> {
    runner.run(cwd, args, GIT_OUTPUT_LIMIT_BYTES, cancel).await
}

fn optional_text(output: GitOutput, command: &'static str) -> Result<Option<String>, GitError> {
    if output.exit_code == Some(1) {
        return Ok(None);
    }
    let text = complete_text(output, command)?;
    Ok((!text.is_empty()).then_some(text))
}

pub(super) fn complete_text(output: GitOutput, command: &'static str) -> Result<String, GitError> {
    let output = output.checked()?;
    if output.truncated {
        return Err(GitError::OutputTruncated(command));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
