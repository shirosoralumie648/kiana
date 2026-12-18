//! 将后台执行结果转换为可独立重放的终态记录。

use super::{BackgroundTaskStatus, BackgroundTaskTerminal, TaskUsage, now_millis};

/// 任务最终产出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutcome {
    /// 终态（不能是 Running）。
    pub status: BackgroundTaskStatus,
    /// 原因。
    pub reason: Option<String>,
    /// 退出码。
    pub exit_code: Option<i32>,
    /// 追加到输出文件的最终文本。
    pub output: String,
    /// 任务 usage。
    pub usage: TaskUsage,
    /// 终态验收报告。
    pub acceptance: Option<crate::acceptance::AcceptanceReport>,
    /// 宿主对本次交付的独立核验。未请求核验时不填写，不能据此推断检查通过。
    pub verification: Option<crate::subagent::WorkVerdict>,
}

impl TaskOutcome {
    /// 正常完成。
    pub fn completed(output: impl Into<String>) -> Self {
        Self {
            status: BackgroundTaskStatus::Completed,
            reason: None,
            exit_code: Some(0),
            output: output.into(),
            usage: TaskUsage::default(),
            verification: None,
            acceptance: None,
        }
    }

    /// 失败。
    pub fn failed(reason: impl Into<String>) -> Self {
        Self {
            status: BackgroundTaskStatus::Failed,
            reason: Some(reason.into()),
            exit_code: None,
            output: String::new(),
            usage: TaskUsage::default(),
            verification: None,
            acceptance: None,
        }
    }

    /// 取消。
    pub fn cancelled() -> Self {
        Self {
            status: BackgroundTaskStatus::Cancelled,
            reason: Some("cancelled".to_string()),
            exit_code: None,
            output: String::new(),
            usage: TaskUsage::default(),
            verification: None,
            acceptance: None,
        }
    }

    /// 超时。
    pub fn timed_out(reason: impl Into<String>) -> Self {
        Self {
            status: BackgroundTaskStatus::TimedOut,
            reason: Some(reason.into()),
            exit_code: None,
            output: String::new(),
            usage: TaskUsage::default(),
            verification: None,
            acceptance: None,
        }
    }

    /// 独立核验不改写执行状态和确定性检查。旧客户端仍可从原因字段显示结果。
    pub(crate) fn record_verification(&mut self, verdict: crate::subagent::WorkVerdict) {
        self.verification = Some(verdict);
        let label = format!("Host verification: {}", verdict.as_str());
        self.reason = Some(match self.reason.take() {
            Some(reason) => format!("{label}. {reason}"),
            None => label,
        });
    }

    /// 普通结束和故障恢复走同一条终态转换，避免两处分别维护字段。
    pub(in crate::background) fn into_terminal(self) -> BackgroundTaskTerminal {
        BackgroundTaskTerminal {
            status: self.status,
            reason: self.reason,
            exit_code: self.exit_code,
            usage: self.usage,
            verification: self.verification,
            acceptance: self.acceptance,
            finished_at_ms: now_millis(),
        }
    }

    /// 附加 usage（builder）。
    pub fn with_usage(mut self, usage: TaskUsage) -> Self {
        self.usage = usage;
        self
    }

    /// 附加验收报告（builder）。
    pub fn with_acceptance(
        mut self,
        acceptance: Option<crate::acceptance::AcceptanceReport>,
    ) -> Self {
        self.acceptance = acceptance;
        self
    }

    /// 附加输出（builder）。
    pub fn with_output(mut self, output: impl Into<String>) -> Self {
        self.output = output.into();
        self
    }
}
