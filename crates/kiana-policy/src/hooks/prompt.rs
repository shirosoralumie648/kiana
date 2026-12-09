//! Prompt handler 配置、模型执行接口和 JSON 决策契约。

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use crate::hooks::config::{HookEnforcement, HookFailurePolicy};
use crate::hooks::event::HookEvent;
use crate::hooks::if_condition::IfCondition;

/// Prompt hook 默认超时（秒）。
pub const DEFAULT_PROMPT_TIMEOUT: Duration = Duration::from_secs(30);

/// Prompt handler 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptHookConfig {
    /// prompt 模板。`$ARGUMENTS` 在执行时替换成 hook 输入的 JSON。
    pub prompt: String,
    /// 超时，默认 [`DEFAULT_PROMPT_TIMEOUT`]，允许范围 (0, 3600] 秒。
    pub timeout: Duration,
    /// 模型覆盖。`None` 使用会话当前模型。
    pub model: Option<String>,
    /// 可选的 `if` 条件。
    pub if_condition: Option<IfCondition>,
    /// 首次成功后不再执行。
    pub once: bool,
    /// 执行中的状态文案。
    pub status_message: Option<String>,
    /// 钩子强制执行模式。
    pub enforcement: HookEnforcement,
    /// 钩子执行失败时的策略。
    pub on_failure: HookFailurePolicy,
}

impl PromptHookConfig {
    /// 执行失败是否必须阻断。
    pub const fn failure_blocks(&self) -> bool {
        self.enforcement.blocks_on_failure(self.on_failure)
    }
}

/// 交给宿主模型执行器的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptHookRequest {
    /// 已渲染的 prompt，含 hook 输入 JSON。
    pub prompt: String,
    /// 配置中的模型覆盖。
    pub model: Option<String>,
}

/// 模型原始响应。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptHookResponse {
    /// 实际响应模型的 ID。
    pub model: String,
    /// 模型返回的文本。
    pub text: String,
}

/// 无法完成一次 prompt hook 模型评估。
#[derive(Debug, thiserror::Error)]
pub enum PromptHookError {
    /// 当前模型或配置指定的模型不可用。
    #[error("{0}")]
    Model(String),
    /// 模型请求失败。
    #[error("{0}")]
    Request(String),
    /// 选定模型返回了错误，携带实际响应的模型 ID。
    #[error("{message}")]
    Provider { model: String, message: String },
    /// 无法从模型响应读取布尔决策。
    #[error("{0}")]
    InvalidResponse(&'static str),
}

/// 单次模型请求。被取消或超时时，runner 会丢弃 future。
pub type PromptHookFuture<'a> =
    Pin<Box<dyn Future<Output = Result<PromptHookResponse, PromptHookError>> + Send + 'a>>;

/// Prompt hook 的运行状态通知。
pub enum PromptHookStatus<'a> {
    /// 开始执行，携带配置中的 `statusMessage`。
    Started(Option<&'a str>),
    /// 执行结束。
    Finished,
}

/// 由宿主提供的独立模型评估。
pub trait PromptHookExecutor: Send + Sync {
    /// 返回所选模型的 ID 和请求 future。实现方应在 future 被丢弃时取消底层请求。
    fn execute(
        &self,
        request: PromptHookRequest,
    ) -> Result<(String, PromptHookFuture<'_>), PromptHookError>;

    /// 向宿主报告实际执行的 hook 生命周期。
    fn status(&self, _event: HookEvent, _status: PromptHookStatus<'_>) {}
}

pub(crate) fn render_prompt(template: &str, input_json: &str) -> String {
    if template.contains("$ARGUMENTS") {
        template.replace("$ARGUMENTS", input_json)
    } else {
        format!("{template}\n\n{input_json}")
    }
}

pub(crate) fn parse_response(text: &str) -> Result<(bool, Option<String>), PromptHookError> {
    let text = text.trim();
    let json = match text.split_once('\n') {
        Some((opening, rest)) if opening.trim_end() == "```json" => rest
            .rsplit_once('\n')
            .filter(|(_, closing)| closing.trim_start() == "```")
            .map(|(body, _)| body)
            .ok_or(PromptHookError::InvalidResponse("invalid JSON code block"))?,
        _ => text,
    };
    let value = kiana_json::parse(json)
        .map_err(|_| PromptHookError::InvalidResponse("invalid JSON response"))?;
    let ok = value.get("ok").and_then(serde_json::Value::as_bool).ok_or(
        PromptHookError::InvalidResponse("JSON response must contain a boolean `ok` field"),
    )?;
    let reason = value
        .get("reason")
        .map(|reason| {
            reason.as_str().ok_or(PromptHookError::InvalidResponse(
                "JSON response `reason` must be a string",
            ))
        })
        .transpose()?;
    Ok((ok, reason.filter(|_| !ok).map(str::to_owned)))
}
