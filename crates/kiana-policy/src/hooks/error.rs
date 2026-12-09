//! 本 crate 的 typed error。

/// 调用方错误。
///
/// 单个 hook 的失败（spawn 失败、非零退出、超时、非法 JSON、HTTP 非 2xx）不会变成
/// `HookError`，而是进入 [`crate::hooks::HookOutcome::warnings`] 与审计。启用失败关闭时，
/// 聚合结果还会给出 `Deny`。这里的错误表示调用方需要修正输入或配置。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HookError {
    /// 递归深度超过 `HookRunnerConfig::max_depth`。
    #[error("hook recursion depth {depth} exceeds limit {limit}")]
    RecursionLimit {
        /// 当前深度。
        depth: u32,
        /// 允许的最大深度。
        limit: u32,
    },

    /// 事件输入缺少必要字段（例如工具事件没有 `tool_name`）。
    #[error("invalid hook input: {0}")]
    InvalidInput(String),

    /// runner 配置非法（目前只有 HTTP URL 白名单正则编译失败）。
    #[error("invalid hook configuration: {0}")]
    Config(String),
}

/// hooks 配置条目的 typed 错误。
///
/// `path` 是 JSON 字段路径（形如 `hooks.PreToolUse.0.hooks.1.once`），`code` 是稳定
/// 错误代码（进入诊断的 `code` 字段），`message` 是人类可读说明。宽松解析把它折成
/// 一条诊断并跳过该条目；严格解析（`HooksConfig::from_value_strict`）把它返回调用方。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("hooks config error at {path}: {message}")]
pub struct HookConfigError {
    /// JSON 字段路径。
    pub path: String,
    /// 稳定错误代码（`hook_config_*`）。
    pub code: &'static str,
    /// 人类可读说明。
    pub message: String,
}

impl HookConfigError {
    /// 构造一条错误。
    pub fn new(path: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            code,
            message: message.into(),
        }
    }
}
