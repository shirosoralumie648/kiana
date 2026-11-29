//! 写盘前向用户展示并确认文件差异。

use std::path::PathBuf;

use async_trait::async_trait;
use kiana_agent_core::AgentToolError;
use tokio_util::sync::CancellationToken;

/// 待确认的完整文件内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffPresentRequest {
    pub path: PathBuf,
    pub old_content: String,
    pub new_content: String,
    pub read_only: bool,
}

/// 差异确认结果。取消始终中止写盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffPresentOutcome {
    Accepted { content: String },
    Rejected,
    Unavailable { fallback_reason: &'static str },
    Cancelled,
}

/// 可选的文件差异展示接口。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait DiffPresenter: Send + Sync {
    async fn present(
        &self,
        request: DiffPresentRequest,
        cancel: &CancellationToken,
    ) -> DiffPresentOutcome;
}

pub(crate) async fn confirm_diff(
    presenter: &dyn DiffPresenter,
    request: DiffPresentRequest,
    signal: Option<&CancellationToken>,
) -> Result<(String, Option<&'static str>), AgentToolError> {
    let cancel = signal.cloned().unwrap_or_default();
    let proposed = request.new_content.clone();
    let outcome = tokio::select! {
        biased;
        () = cancel.cancelled() => DiffPresentOutcome::Cancelled,
        outcome = presenter.present(request, &cancel) => outcome,
    };
    let message = match outcome {
        DiffPresentOutcome::Accepted { content } => return Ok((content, None)),
        DiffPresentOutcome::Unavailable { fallback_reason } => {
            let fallback = matches!(fallback_reason, "timeout" | "transport");
            return Ok((proposed, fallback.then_some(fallback_reason)));
        }
        DiffPresentOutcome::Rejected => "diff rejected by user",
        DiffPresentOutcome::Cancelled => "Operation aborted",
    };
    Err(AgentToolError {
        message: message.to_string(),
        name: None,
        stack: None,
    })
}
