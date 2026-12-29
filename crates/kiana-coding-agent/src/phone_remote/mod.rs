//! 手机接着聊：一次性二维码、账号中继和端到端加密帧。

use thiserror::Error;

pub mod e2ee;
pub mod gate;
pub mod pairing;
pub mod qr;
pub mod relay;
pub mod state;
pub mod wire;

/// 手机接续各模块共用的错误类型；只有 UI 边界才转成给用户看的文本。
#[derive(Debug, Error)]
pub enum PhoneError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Cloud(#[from] kiana_config::cloud::CloudError),
    /// 云端中继拒绝连接（HTTP 状态码）。401/403/404/410 说明配对已失效，不该无限重试。
    #[error("手机中继拒绝连接（HTTP {status}）")]
    RelayRejected { status: u16 },
}

impl PhoneError {
    pub(crate) fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}
