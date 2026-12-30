//! 云端请求的错误类别。界面层按类别给出不同的下一步。

use thiserror::Error;

/// 云端请求、设备凭据和个人 PM 的错误类别。
///
/// 库只给出类别，不拼界面整句；`kiana-coding-agent` 的 `cloud_error` 模块按
/// `kind()` 取本地化文案和下一步。
#[derive(Debug, Error)]
pub enum CloudError {
    #[error("离线模式下已禁用云端连接")]
    Offline,
    #[error("请先运行 kiana login --device-code。")]
    NotSignedIn,
    #[error("设备登录已过期或被吊销，请运行 kiana login --device-code")]
    SessionExpired,
    #[error("设备凭据无效，请重新运行 kiana login --device-code")]
    InvalidCredential,
    #[error("设备凭据文件已损坏：{path}")]
    CorruptCredentials {
        path: String,
        #[source]
        source: Option<serde_json::Error>,
    },
    #[error("当前设备没有操作权限。如需撤销其他设备，请在网页重新登录后打开设备页。")]
    Forbidden,
    #[error("请求过于频繁或云端额度已用完，请稍后重试或查看用量")]
    RateLimited,
    #[error("云端请求失败（HTTP {status}）")]
    Server { status: u16 },
    #[error("云端请求失败（HTTP {status}）")]
    HttpStatus { status: u16 },
    #[error("无法连接 Kiana 云端，请检查服务地址和网络")]
    Timeout(#[source] reqwest::Error),
    #[error("无法连接 Kiana 云端，请检查服务地址和网络")]
    Network(#[source] reqwest::Error),
    #[error("云端响应中断")]
    ResponseInterrupted(#[source] reqwest::Error),
    #[error("云端响应超过大小限制")]
    ResponseTooLarge { limit: usize },
    #[error("无法读取云端响应")]
    InvalidResponse(#[source] serde_json::Error),
    #[error("设备授权响应无效")]
    InvalidDeviceAuthResponse,
    #[error("设备授权需要 HTTPS Worker 地址或本机回环 HTTP 地址")]
    InvalidOrigin,
    #[error("已保存的账号服务地址无效：{}", saved_origin_reason(.reason))]
    InvalidSavedOrigin { reason: &'static str },
    #[error("KIANA_API_BASE_URL 无效")]
    InvalidApiBaseUrl,
    #[error("无效的云端路径")]
    InvalidPath,
    #[error("无法初始化云端连接")]
    ClientBuild(#[source] reqwest::Error),
    #[error("请提供有效的设备 ID")]
    InvalidDeviceId,
    #[error("{}：{path}", io_message(.context))]
    Io {
        context: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("无法读取个人设置。")]
    SettingsRead,
    #[error("pm.location 只接受 local、cloud、HTTPS 服务地址或本机回环地址。")]
    InvalidPmLocation,
    #[error("请检查 pm.location。")]
    CheckPmLocation,
    #[error("无法创建 PM 连接。")]
    PmClientBuild(#[source] reqwest::Error),
    #[error("无效的 PM 服务地址。")]
    InvalidLocation,
    #[error("该地址没有可用的个人 PM。")]
    NoPersonalPm,
    #[error("登录身份已变更，请重新打开 Work。")]
    IdentityChanged,
    #[error("PM 访问授权失败。")]
    GrantFailed,
    #[error("{0}")]
    Message(String),
}

/// `InvalidSavedOrigin` 的 Display 文案：按原因给出可读的诊断。
fn saved_origin_reason(reason: &str) -> &'static str {
    match reason {
        "content" => "需要 HTTPS Worker 地址或本机回环 HTTP 地址",
        "format" => "地址格式无法解析",
        "permissions" => "文件权限过宽或存在硬链接",
        "file" => "不是普通文件或文件过大",
        "encoding" => "不是 UTF-8 文本",
        _ => "未知原因",
    }
}

/// `Io` 的 Display 文案：按调用点给出可读的中文诊断，不把内部 context 名露给用户。
fn io_message(context: &str) -> &'static str {
    match context {
        "create_dir" => "无法创建设备凭据目录",
        "write" => "设备凭据写入失败，请检查用户目录权限",
        "remove" => "无法移除本机设备凭据",
        "read" => "无法读取设备凭据文件",
        "origin_create_dir" => "无法创建账号服务地址目录",
        "origin_write" => "账号服务地址写入失败，请检查用户目录权限",
        "origin_read" => "无法读取账号服务地址文件",
        _ => "设备凭据读写失败",
    }
}

impl CloudError {
    /// 界面层查 `cloud.error.<kind>` / `cloud.next.<kind>` 用的类别名。
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::NotSignedIn => "not_signed_in",
            Self::SessionExpired => "session_expired",
            Self::InvalidCredential => "invalid_credential",
            Self::CorruptCredentials { .. } => "corrupt_credentials",
            Self::Forbidden => "forbidden",
            Self::RateLimited => "rate_limited",
            Self::Server { .. } => "server",
            Self::HttpStatus { .. } => "http_status",
            Self::Timeout(_) => "timeout",
            Self::Network(_) => "network",
            Self::ResponseInterrupted(_) => "response_interrupted",
            Self::ResponseTooLarge { .. } => "response_too_large",
            Self::InvalidResponse(_) => "invalid_response",
            Self::InvalidDeviceAuthResponse => "invalid_device_auth_response",
            Self::InvalidOrigin => "invalid_origin",
            Self::InvalidSavedOrigin { .. } => "invalid_saved_origin",
            Self::InvalidApiBaseUrl => "invalid_api_base_url",
            Self::InvalidPath => "invalid_path",
            Self::ClientBuild(_) => "client_build",
            Self::InvalidDeviceId => "invalid_device_id",
            Self::Io { .. } => "io",
            Self::SettingsRead => "settings_read",
            Self::InvalidPmLocation => "invalid_pm_location",
            Self::CheckPmLocation => "check_pm_location",
            Self::PmClientBuild(_) => "pm_client_build",
            Self::InvalidLocation => "invalid_location",
            Self::NoPersonalPm => "no_personal_pm",
            Self::IdentityChanged => "identity_changed",
            Self::GrantFailed => "grant_failed",
            Self::Message(_) => "other",
        }
    }
}

impl From<String> for CloudError {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for CloudError {
    fn from(message: &str) -> Self {
        Self::Message(message.to_owned())
    }
}
