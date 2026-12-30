//! 本地 Git 仓库探测和有界的只读查询。

pub mod diff;
pub mod info;
pub(crate) mod inspection;
pub mod process;
pub mod repo;
pub mod status;
pub mod tools;

pub use diff::{DEFAULT_GIT_DIFF_MAX_BYTES, GitDiff, GitDiffScope, collect_git_diff};
pub use info::{
    current_branch, default_branch, git_user_name, merge_base_with_head, recent_commits,
};
pub use process::{
    DEFAULT_GIT_TIMEOUT, GIT_OUTPUT_LIMIT_BYTES, GitOutput, GitRunner, GitStreamSink,
    SystemGitRunner,
};
pub use repo::{GitRepoError, RepositoryIdentity, detect_repository_identity};
pub use status::{GitStatusSnapshot, collect_git_status_snapshot, format_git_status_prompt};

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git command could not be started: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("git command I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("git command timed out")]
    TimedOut,
    #[error("git command cancelled")]
    Cancelled,
    #[error("git command failed (exit code {exit_code:?}): {stderr}")]
    CommandFailed {
        exit_code: Option<i32>,
        stderr: String,
    },
    #[error("git {0} output exceeded the capture limit")]
    OutputTruncated(&'static str),
    #[error("git {0} returned invalid output")]
    InvalidOutput(&'static str),
    #[error("Not a git repository")]
    NotARepository,
    #[error("{0}")]
    SubmoduleDirty(String),
    #[error(transparent)]
    Repository(#[from] GitRepoError),
}
