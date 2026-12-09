//! 扩展宿主边界的结构化错误。

/// 新版扩展边界的可恢复错误。
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExtensionApiError {
    /// 扩展实例已被替换或卸载。
    #[error("extension instance is no longer active")]
    StaleInstance,
    /// 扩展运行时或请求的服务尚未初始化。
    #[error("extension runtime is not initialized")]
    NotInitialized,
    /// 注册或调用的 schema 无效。
    #[error("invalid extension schema: {message}")]
    InvalidSchema { message: String },
    /// 注册名称已被使用。
    #[error("extension registration already exists: {name}")]
    DuplicateRegistration { name: String },
    /// 经宿主批准的能力不覆盖此操作。
    #[error("extension capability denied: {capability}")]
    CapabilityDenied { capability: &'static str },
    /// JSON 编解码失败。
    #[error("extension JSON conversion failed: {0}")]
    Serialization(#[from] serde_json::Error),
}
