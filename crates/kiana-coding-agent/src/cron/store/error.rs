use super::{CronStoreError, ScheduleError};
use thiserror::Error;

/// cron 错误。
#[derive(Debug, Error)]
pub enum CronError {
    /// 调度表达式错误。
    #[error("schedule error: {0}")]
    Schedule(#[from] ScheduleError),
    /// 持久化错误。
    #[error("cron store error: {0}")]
    Store(#[from] CronStoreError),
    /// job 字段不合法。
    #[error("invalid cron job: {0}")]
    InvalidJob(String),
    /// 扫描失败时仍保留已经发现的用户警告。
    #[error("{source}; cron warnings: {warnings}")]
    TickWithWarnings {
        /// 本轮此前发现的警告。
        warnings: String,
        /// 原始失败。
        source: Box<CronError>,
    },
    /// job 不存在。
    #[error("cron job {0:?} does not exist")]
    JobNotFound(String),
    /// execution 不存在。
    #[error("cron execution {0:?} does not exist")]
    ExecutionNotFound(String),
    /// 同一行 delivery 已被 claim。
    #[error("delivery for execution {0:?} was already claimed")]
    DeliveryAlreadyClaimed(String),
    /// delivery 的 owner 已死亡，结果永久 unknown。
    #[error("delivery for execution {0:?} is permanently unknown")]
    DeliveryUnknown(String),
    /// delivery claim token 不匹配。
    #[error("delivery claim token mismatch for execution {0:?}")]
    DeliveryTokenMismatch(String),
    /// 脚本逃逸受管目录。
    #[error("script {0:?} escapes the managed script directory")]
    ScriptEscape(String),
}
