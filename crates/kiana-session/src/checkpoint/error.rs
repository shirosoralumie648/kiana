use std::path::{Path, PathBuf};

/// checkpoint 错误。
#[derive(Debug, thiserror::Error)]
pub enum CheckpointError {
    /// IO 错误。
    #[error("checkpoint io error: {0}")]
    Io(#[from] std::io::Error),
    /// git 命令失败。
    #[error("git {args} failed (status {status:?}): {stderr}")]
    Git {
        /// 命令行（已脱敏，不含环境变量）。
        args: String,
        /// 退出码。
        status: Option<i32>,
        /// stderr。
        stderr: String,
    },
    /// 目录不存在或不是目录。
    #[error("workdir is not a directory: {0}")]
    NotADirectory(String),
    /// 过宽目录。
    #[error("refusing to checkpoint a too-broad directory: {0}")]
    TooBroad(String),
    /// 没有 checkpoint。
    #[error("no checkpoint exists for workdir {0}")]
    NoCheckpoint(String),
    /// commit 格式非法。
    #[error("invalid checkpoint commit: {0}")]
    InvalidCommit(String),
    /// The requested prefix matches multiple checkpoints in this workspace.
    #[error("ambiguous checkpoint prefix {prefix}: {candidates:?}")]
    AmbiguousCommit {
        prefix: String,
        candidates: Vec<String>,
    },
    /// checkpoint 含嵌套 git repo / gitlink。
    #[error("checkpoint contains nested git repositories: {paths:?}")]
    NestedRepository {
        /// 被拒绝的路径。
        paths: Vec<String>,
    },
    /// 恢复中途失败。
    #[error("restore failed for {path}: {message} (rolled_back={rolled_back})")]
    RestoreFailed {
        /// 失败路径。
        path: String,
        /// 错误信息。
        message: String,
        /// 是否已回滚。
        rolled_back: bool,
    },
    /// The live path changed during a guarded checkpoint write.
    #[error("无法安全恢复 {path:?}：{reason}")]
    RestoreRace {
        /// Destination whose contents changed.
        path: PathBuf,
        /// Details including the exact recovery location, when applicable.
        reason: String,
    },
    /// A displaced file was kept because its original path could not safely be reused.
    #[error("无法安全恢复 {path:?}：{reason}。被移出的文件保存在 {recovery:?}")]
    RestoreRecovery {
        /// Original destination.
        path: Box<Path>,
        /// Failure that prevented automatic recovery.
        reason: Box<str>,
        /// Exact path of the retained file.
        recovery: PathBuf,
    },
    /// metadata 损坏。
    #[error("invalid checkpoint metadata: {0}")]
    Metadata(String),
}
