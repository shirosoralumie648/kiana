//! 定时任务的运行状态、停止原因、通知和调度结果。
//!
//! 这些字段都带默认值：旧格式任务记录没有它们时按活跃、未运行过处理，
//! 不需要迁移；新记录写出的字段旧程序也会作为未知字段忽略。

use serde::{Deserialize, Deserializer, Serialize};

use super::time::parse_iso8601;

/// 任务生命周期状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CronJobStatus {
    /// 正常运行。
    #[default]
    Active,
    /// 暂停（用户暂停或连续失败）。
    Paused,
    /// 正常结束（到期、次数上限、脚本结束或一次性任务完成）。
    Finished,
    /// 因执行失败停下。
    Failed,
}

/// 任务暂停、结束或失败的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CronJobReason {
    /// 用户手动停用。
    #[serde(alias = "paused")]
    UserPaused,
    /// 到达截止时间。
    #[serde(alias = "deadline")]
    DeadlineReached,
    /// 达到运行次数上限。
    #[serde(alias = "max_runs")]
    MaxRunsReached,
    /// 脚本返回 `finish: true`。
    #[serde(alias = "finish")]
    ScriptFinished,
    /// 脚本或模型回合出错。
    #[serde(alias = "script_error")]
    ScriptFailed,
    /// 连续失败达到上限，自动暂停。
    ConsecutiveFailures,
    /// 一次性任务正常完成。
    OneShotCompleted,
    /// 一次性任务错过槽位。
    Missed,
    /// 执行被取消。
    Cancelled,
    /// 执行结果未知。
    Unknown,
}

impl CronJobReason {
    /// 给用户看的通知文案。
    pub fn notice_message(self, job_id: &str) -> String {
        match self {
            Self::UserPaused => format!("定时任务 {job_id} 已暂停（用户暂停）"),
            Self::DeadlineReached => format!("定时任务 {job_id} 已到截止时间，已停止"),
            Self::MaxRunsReached => format!("定时任务 {job_id} 已达到运行次数上限，已停止"),
            Self::ScriptFinished => format!("定时任务 {job_id} 已按脚本要求结束"),
            Self::ScriptFailed => format!("定时任务 {job_id} 执行失败"),
            Self::ConsecutiveFailures => format!("定时任务 {job_id} 连续失败 3 次，已自动暂停"),
            Self::OneShotCompleted => format!("定时任务 {job_id} 已完成一次性执行"),
            Self::Missed => format!("定时任务 {job_id} 错过了一次执行"),
            Self::Cancelled => format!("定时任务 {job_id} 已取消"),
            Self::Unknown => format!("定时任务 {job_id} 执行结果未知"),
        }
    }
}

/// 一次成功执行的实际结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionOutcome {
    /// 调用了模型。
    ModelTurn,
    /// 脚本判断没有变化，跳过模型。
    SkippedNoChange,
}

/// dispatcher 返回给调度器的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchOutcome {
    /// 脚本判断没有变化，没有调用模型。
    #[serde(default, skip_serializing_if = "is_false")]
    pub skipped: bool,
    /// 脚本要求本次执行后结束任务。
    #[serde(default, skip_serializing_if = "is_false")]
    pub finish: bool,
    /// 脚本给出的原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 需要通知用户的一次任务状态变化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobNotice {
    /// 任务 id。
    pub job_id: String,
    /// 原因。
    pub reason: CronJobReason,
    /// 展示给用户的文案。
    pub message: String,
}

impl JobNotice {
    /// 构造通知；`detail` 非空时附在文案后。
    pub fn new(job_id: impl Into<String>, reason: CronJobReason, detail: Option<&str>) -> Self {
        let job_id = job_id.into();
        let mut message = reason.notice_message(&job_id);
        if let Some(detail) = detail.map(str::trim).filter(|detail| !detail.is_empty()) {
            message.push('：');
            message.push_str(detail);
        }
        Self {
            job_id,
            reason,
            message,
        }
    }
}

/// 旧记录缺省 `status` 时视为活跃，写盘时省略。
pub(super) fn is_active_status(status: &CronJobStatus) -> bool {
    *status == CronJobStatus::Active
}

pub(super) fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

pub(super) fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

pub(super) fn is_false(value: &bool) -> bool {
    !*value
}

/// `deadline` 接受 Unix 秒整数或 ISO 8601 字符串。
pub(super) fn deserialize_optional_deadline<'de, D>(
    deserializer: D,
) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum DeadlineValue {
        Seconds(i64),
        Text(String),
    }

    let value = Option::<DeadlineValue>::deserialize(deserializer)?;
    match value {
        None => Ok(None),
        Some(DeadlineValue::Seconds(seconds)) => Ok(Some(seconds)),
        Some(DeadlineValue::Text(text)) => parse_iso8601(&text)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}
