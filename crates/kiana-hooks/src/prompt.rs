//! Prompt handler 的配置类型。模型调用、`$ARGUMENTS` 替换与 `{ok, reason}`
//! 响应处理在 WP06-S9 实现。

use std::time::Duration;

use crate::if_condition::IfCondition;

/// Prompt hook 默认超时（秒）。
pub const DEFAULT_PROMPT_TIMEOUT: Duration = Duration::from_secs(30);

/// Prompt handler 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptHookConfig {
    /// prompt 模板。`$ARGUMENTS` 在执行时替换成 hook 输入的 JSON（S9）。
    pub prompt: String,
    /// 超时，默认 [`DEFAULT_PROMPT_TIMEOUT`]，允许范围 (0, 3600] 秒。
    pub timeout: Duration,
    /// 模型覆盖。`None` 由会话选默认小模型。
    pub model: Option<String>,
    /// 可选的 `if` 条件。
    pub if_condition: Option<IfCondition>,
    /// 只执行一次（生命周期在 S3 实现）。
    pub once: bool,
    /// 执行中的状态文案。
    pub status_message: Option<String>,
}
