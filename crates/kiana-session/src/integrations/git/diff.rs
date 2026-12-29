//! 工作区、暂存区与 HEAD 之间的统一 diff。

use std::path::Path;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::info::{complete_text, has_head};
use super::{GitError, GitRunner, detect_repository_identity};

pub const DEFAULT_GIT_DIFF_MAX_BYTES: usize = 100 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GitDiffScope {
    /// 比较工作区与索引。
    Working,
    /// 比较索引与 HEAD。
    Staged,
    /// 比较工作区中的已跟踪文件与 HEAD。
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDiff {
    pub text: String,
    pub truncated: bool,
}

pub async fn collect_git_diff(
    runner: &dyn GitRunner,
    cwd: &Path,
    scope: GitDiffScope,
    path_filter: Option<&str>,
    max_bytes: Option<usize>,
    cancel: &CancellationToken,
) -> Result<GitDiff, GitError> {
    if detect_repository_identity(cwd)?.is_none() {
        return Err(GitError::NotARepository);
    }
    let mut args = vec![
        "-c",
        "core.fsmonitor=false",
        "--literal-pathspecs",
        "diff",
        "--patch",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        // 子代理可以在仓库子目录里调用；`--relative` 让 Git 只输出当前目录下的改动，
        // 不把工作区外的兄弟目录 diff 带进结果。
        "--relative",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    let baseline;
    match scope {
        GitDiffScope::Working => {}
        GitDiffScope::Staged => args.push("--cached"),
        GitDiffScope::All => {
            baseline = if has_head(runner, cwd, cancel).await? {
                "HEAD".to_owned()
            } else {
                // 空树也适用于尚未有第一次提交的 SHA-256 仓库。
                let output = runner
                    .run(cwd, &["hash-object", "-t", "tree", "--stdin"], 128, cancel)
                    .await?;
                let oid = complete_text(output, "hash-object")?;
                if !matches!(oid.len(), 40 | 64)
                    || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(GitError::InvalidOutput("hash-object"));
                }
                oid
            };
            args.push(&baseline);
        }
    }
    args.push("--");
    if let Some(path) = path_filter {
        args.push(path);
    }

    let limit = max_bytes
        .unwrap_or(DEFAULT_GIT_DIFF_MAX_BYTES)
        .min(super::GIT_OUTPUT_LIMIT_BYTES);
    let output = runner.run(cwd, &args, limit, cancel).await?.checked()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let truncated = output.truncated || text.len() > limit;
    text.truncate(text.floor_char_boundary(limit));
    Ok(GitDiff { text, truncated })
}
