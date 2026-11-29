//! 外部权限回调抽象（WP13-S9 / S10 / S12 共享契约）。
//!
//! 当权限引擎返回 `Ask` 时，宿主可通过本 trait 将审批外包给 stdio 控制桥
//! 或隐藏的 MCP 权限工具。trait 与 future 保持 `Send + Sync`，便于存放在 `Core` 中。

use std::future::Future;
use std::pin::Pin;

use kiana_headless_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use tokio_util::sync::CancellationToken;

/// 外部权限回调的异步返回类型。
pub type ExternalPermissionFuture<'a> = Pin<
    Box<dyn Future<Output = Result<PermissionPromptOutcome, ExternalPermissionError>> + Send + 'a>,
>;

/// 外部权限回调失败分类（文案与 WP13 §0.6 严格一致）。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExternalPermissionError {
    /// 等待审批期间请求被取消或中止。
    #[error("Permission prompt was aborted.")]
    Aborted,
    /// 工具或宿主返回非文本/结构不合法的结果（原文透传）。
    #[error("{0}")]
    InvalidResult(String),
    /// 宿主返回 error 或调用失败。
    #[error("Tool permission request failed: {0}")]
    RequestFailed(String),
}

/// 外部权限审批处理器（优先级高于 `--yes` 自动放行与无 UI 拒绝）。
pub trait ExternalPermissionHandler: Send + Sync {
    /// 询问外部宿主是否允许本次工具调用；取消令牌触发时须尽快中止。
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_>;
}
