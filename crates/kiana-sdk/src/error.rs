use std::io;

/// 启动、传输或结束 Kiana 会话时发生的错误。
#[derive(Debug, thiserror::Error)]
pub enum SdkError {
    #[error("Failed to spawn Kiana: {0}")]
    Spawn(#[source] io::Error),
    #[error("Kiana I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Kiana protocol error: {0}")]
    Protocol(String),
    #[error("Kiana exited with code {code:?}. Stderr: {stderr}")]
    Exit { code: Option<i32>, stderr: String },
    #[error("Kiana session is closed")]
    Closed,
    #[error("Kiana operation was cancelled")]
    Cancelled,
}

impl From<kiana_headless_protocol::ProtocolError> for SdkError {
    fn from(error: kiana_headless_protocol::ProtocolError) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl SdkError {
    /// 同一个终止错误可能同时交付给查询和多个控制请求。
    pub(crate) fn duplicate(&self) -> Self {
        fn duplicate_io(error: &io::Error) -> io::Error {
            error.raw_os_error().map_or_else(
                || io::Error::new(error.kind(), error.to_string()),
                io::Error::from_raw_os_error,
            )
        }

        match self {
            Self::Spawn(error) => Self::Spawn(duplicate_io(error)),
            Self::Io(error) => Self::Io(duplicate_io(error)),
            Self::Protocol(error) => Self::Protocol(error.clone()),
            Self::Exit { code, stderr } => Self::Exit {
                code: *code,
                stderr: stderr.clone(),
            },
            Self::Closed => Self::Closed,
            Self::Cancelled => Self::Cancelled,
        }
    }
}
