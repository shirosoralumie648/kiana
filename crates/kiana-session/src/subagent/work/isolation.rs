//! 保留执行者的工作区隔离方式和目录信息，供结果展示与后续恢复核对。

use serde::{Deserialize, Serialize};

use crate::subagent::isolation::{IsolatedWorkspace, IsolationBackend, WorkspaceDeltaSummary};
use crate::subagent::runner::SubagentIsolationOutcome;

/// 隔离工作区结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkIsolation {
    /// 工作目录。
    pub path: String,
    /// 实际后端。
    pub backend: IsolationBackend,
    /// 是否保留。
    pub retained: bool,
    /// 需要保留但 ownership 记录写入失败时的错误。
    ///
    /// `retained=false` 也可能表示“保留记录写失败”；
    /// 丢掉这个字段会让宿主把后者当成可以安全丢弃的无改动工作区。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_error: Option<String>,
    /// File changes captured against the isolated workspace snapshot taken before the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<WorkspaceDeltaSummary>,
    /// Reason the runner could not capture an isolated workspace delta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_error: Option<String>,
}

impl From<&SubagentIsolationOutcome> for WorkIsolation {
    fn from(outcome: &SubagentIsolationOutcome) -> Self {
        Self {
            path: outcome.path.clone(),
            backend: outcome.backend,
            retained: outcome.retained,
            retain_error: outcome.retain_error.clone(),
            delta: outcome.delta.clone(),
            delta_error: outcome.delta_error.clone(),
        }
    }
}

impl WorkIsolation {
    /// Build the isolation record for a recovered Work with a known workspace.
    pub(crate) fn from_workspace(workspace: IsolatedWorkspace) -> Self {
        Self {
            path: workspace.root().to_string_lossy().into_owned(),
            backend: workspace.backend(),
            retained: workspace.ownership().retained,
            retain_error: None,
            delta: None,
            delta_error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归（round-16 finding #5）：宿主必须能区分“无改动”与“有改动但保留记录
    /// 写失败”。后者说明工作区仍在本进程里受 `Drop` 保护，但下一个进程可能回收它。
    #[test]
    fn work_isolation_keeps_the_retain_error() {
        let outcome = SubagentIsolationOutcome {
            path: "/tmp/workspace".to_string(),
            backend: IsolationBackend::Reflink,
            retained: false,
            retain_error: Some("ownership record write failed".to_string()),
            delta: None,
            delta_error: None,
        };
        let isolation = WorkIsolation::from(&outcome);
        assert_eq!(
            isolation.retain_error.as_deref(),
            Some("ownership record write failed")
        );
    }
}
