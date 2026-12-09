//! Hooks 配置模型与宽松解析。
//!
//! 配置形态：`{ Event: [{ matcher, hooks: [...] }] }`。解析是**按条目宽松**的：
//! 未知事件、非法 matcher、非法 handler 都会生成诊断并跳过该条目，其它条目照常
//! 加载。这样用户 settings 里一个坏 hook 不会让整个会话失去全部 hooks。

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;

use crate::hooks::error::HookConfigError;
use crate::hooks::event::HookEvent;
use crate::hooks::if_condition::IfCondition;
use crate::hooks::matcher::HookMatcher;
use crate::hooks::prompt::PromptHookConfig;

use self::diagnostics::unknown_event;
use self::groups::parse_group_at;
pub(crate) use self::handlers::parse_handler;

mod diagnostics;
mod groups;
mod handlers;

/// Command hook 默认超时（秒）。
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// HTTP hook 默认超时（秒）。
pub const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(30);

const INVALID_CONFIG: &str = "hook_config_invalid";
const INVALID_TYPE: &str = "hook_config_invalid_type";
const EXPECTED_HOOKS_OBJECT: &str =
    "`hooks` needs an object keyed by event name. Use an object such as {\"PreToolUse\": []}.";
const EXPECTED_EVENT_ARRAY: &str =
    "This event needs an array of hook groups. Use an array such as [{\"hooks\": []}].";

/// 钩子执行失败时是否必须拒绝。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEnforcement {
    /// 采用 handler 自己的失败策略。
    #[default]
    Advisory,
    /// 失败时一律拒绝。
    Enforcing,
}

impl HookEnforcement {
    pub(crate) const fn blocks_on_failure(self, policy: HookFailurePolicy) -> bool {
        matches!(self, Self::Enforcing) || matches!(policy, HookFailurePolicy::Block)
    }
}

/// 对执行或输出协议错误的处理策略。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HookFailurePolicy {
    /// 记录告警并继续。
    #[default]
    Warn,
    /// 拒绝当前操作。
    Block,
}

/// Command handler 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandHookConfig {
    /// shell 命令（`/bin/sh -c` / Windows `cmd /C`）。
    pub command: String,
    /// 超时；默认 [`DEFAULT_COMMAND_TIMEOUT`]。
    pub timeout: Duration,
    /// 请求后台执行。要求失败时阻断的钩子仍同步运行。
    pub is_async: bool,
    /// 可选的 `if` 条件，只在 PreToolUse、PostToolUse、PostToolUseFailure 和
    /// PermissionRequest 上合法。
    pub if_condition: Option<IfCondition>,
    /// 首次成功后不再执行。
    pub once: bool,
    /// 执行中的状态文案。
    pub status_message: Option<String>,
    /// 异步执行结束后若 hook 需要模型继续，唤醒本轮，隐含 `is_async = true`。
    pub async_rewake: bool,
    /// 钩子强制执行模式。
    pub enforcement: HookEnforcement,
    /// 钩子执行失败时的策略。
    pub on_failure: HookFailurePolicy,
}

impl CommandHookConfig {
    /// 执行失败是否必须阻断。
    pub const fn failure_blocks(&self) -> bool {
        self.enforcement.blocks_on_failure(self.on_failure)
    }
}

/// HTTP handler 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpHookConfig {
    /// POST 目标（http/https）。
    pub url: String,
    /// 额外 header；值中的 `$VAR` 只对 `allowed_env_vars` 生效。
    pub headers: Vec<(String, String)>,
    /// 允许在 header 值中插值的环境变量名。
    pub allowed_env_vars: Vec<String>,
    /// 超时；默认 [`DEFAULT_HTTP_TIMEOUT`]。
    pub timeout: Duration,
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

impl HttpHookConfig {
    /// 执行失败是否必须阻断。
    pub const fn failure_blocks(&self) -> bool {
        self.enforcement.blocks_on_failure(self.on_failure)
    }
}

/// 单个 handler。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookHandlerConfig {
    /// 本地命令。
    Command(CommandHookConfig),
    /// HTTP POST。
    Http(HttpHookConfig),
    /// 由宿主模型执行器执行的 Prompt。
    Prompt(PromptHookConfig),
}

impl HookHandlerConfig {
    /// `if` 条件。
    pub fn if_condition(&self) -> Option<&IfCondition> {
        match self {
            Self::Command(hook) => hook.if_condition.as_ref(),
            Self::Prompt(hook) => hook.if_condition.as_ref(),
            Self::Http(hook) => hook.if_condition.as_ref(),
        }
    }

    /// 首次成功后是否停止运行。
    pub fn once(&self) -> bool {
        match self {
            Self::Command(hook) => hook.once,
            Self::Prompt(hook) => hook.once,
            Self::Http(hook) => hook.once,
        }
    }

    /// 执行中的状态文案。
    pub fn status_message(&self) -> Option<&str> {
        match self {
            Self::Command(hook) => hook.status_message.as_deref(),
            Self::Prompt(hook) => hook.status_message.as_deref(),
            Self::Http(hook) => hook.status_message.as_deref(),
        }
    }

    /// 钩子强制执行模式。
    pub const fn enforcement(&self) -> HookEnforcement {
        match self {
            Self::Command(hook) => hook.enforcement,
            Self::Http(hook) => hook.enforcement,
            Self::Prompt(hook) => hook.enforcement,
        }
    }

    /// 钩子执行失败时的策略。
    pub const fn on_failure(&self) -> HookFailurePolicy {
        match self {
            Self::Command(hook) => hook.on_failure,
            Self::Http(hook) => hook.on_failure,
            Self::Prompt(hook) => hook.on_failure,
        }
    }

    /// 执行失败是否必须阻断。
    pub const fn failure_blocks(&self) -> bool {
        self.enforcement().blocks_on_failure(self.on_failure())
    }
}

/// 一个 `{ matcher, hooks }` 组。
#[derive(Debug, Clone)]
pub struct HookMatcherGroup {
    /// 编译后的 matcher；`None` 等价于匹配全部。
    pub matcher: Option<HookMatcher>,
    /// 组内按声明顺序执行的 handler。
    pub hooks: Vec<HookHandlerConfig>,
}

/// 解析后的 hooks 配置。
#[derive(Debug, Clone, Default)]
pub struct HooksConfig {
    events: BTreeMap<HookEvent, Vec<HookMatcherGroup>>,
}

impl HooksConfig {
    /// 从 settings 的 `hooks` 对象解析。
    pub fn from_value(value: &Value) -> HookConfigLoad {
        let mut load = HookConfigLoad::default();
        let Some(object) = value.as_object() else {
            if !value.is_null() {
                let error = HookConfigError::new("hooks", INVALID_CONFIG, EXPECTED_HOOKS_OBJECT);
                load.diagnostics
                    .push(HookConfigDiagnostic::from_error(None, &error));
            }
            return load;
        };

        for (name, groups_value) in object {
            let Some(event) = HookEvent::from_name(name) else {
                load.diagnostics
                    .push(HookConfigDiagnostic::from_error(None, &unknown_event(name)));
                continue;
            };
            let Some(groups) = groups_value.as_array() else {
                let error = HookConfigError::new(
                    format!("hooks.{}", event.as_str()),
                    INVALID_CONFIG,
                    EXPECTED_EVENT_ARRAY,
                );
                load.diagnostics
                    .push(HookConfigDiagnostic::from_error(Some(event), &error));
                continue;
            };
            for (index, group_value) in groups.iter().enumerate() {
                let mut errors = Vec::new();
                let group = parse_group_at(event, index, group_value, &mut errors);
                load.diagnostics.extend(
                    errors
                        .iter()
                        .map(|error| HookConfigDiagnostic::from_error(Some(event), error)),
                );
                if let Some(group) = group {
                    load.config.events.entry(event).or_default().push(group);
                }
            }
        }
        load
    }

    /// 严格解析：任何非法条目都返回第一个 [`HookConfigError`]。
    ///
    /// `null` 视为空配置。其余语法与 [`Self::from_value`] 相同，遇到非法条目时返回错误。
    pub fn from_value_strict(value: &Value) -> Result<Self, HookConfigError> {
        let mut config = Self::default();
        if value.is_null() {
            return Ok(config);
        }
        let object = value
            .as_object()
            .ok_or_else(|| HookConfigError::new("hooks", INVALID_CONFIG, EXPECTED_HOOKS_OBJECT))?;

        for (name, groups_value) in object {
            let event = HookEvent::from_name(name).ok_or_else(|| unknown_event(name))?;
            let groups = groups_value.as_array().ok_or_else(|| {
                HookConfigError::new(
                    format!("hooks.{}", event.as_str()),
                    INVALID_CONFIG,
                    EXPECTED_EVENT_ARRAY,
                )
            })?;
            for (index, group_value) in groups.iter().enumerate() {
                let mut errors = Vec::new();
                let group = parse_group_at(event, index, group_value, &mut errors);
                if let Some(error) = errors.into_iter().next() {
                    return Err(error);
                }
                if let Some(group) = group {
                    config.events.entry(event).or_default().push(group);
                }
            }
        }
        Ok(config)
    }

    /// 从完整 settings 对象读取 `hooks` 字段。
    pub fn from_settings(settings: &Value) -> HookConfigLoad {
        match settings.get("hooks") {
            Some(value) => Self::from_value(value),
            None => HookConfigLoad::default(),
        }
    }

    /// 某事件的 matcher 组（声明顺序）。
    pub fn event_groups(&self, event: HookEvent) -> &[HookMatcherGroup] {
        self.events.get(&event).map(Vec::as_slice).unwrap_or(&[])
    }

    /// 是否没有任何 hook。
    pub fn is_empty(&self) -> bool {
        self.events.values().all(Vec::is_empty)
    }

    /// 已配置的事件及其组数。
    pub fn event_counts(&self) -> impl Iterator<Item = (HookEvent, usize)> + '_ {
        self.events
            .iter()
            .map(|(event, groups)| (*event, groups.len()))
    }
}

/// 解析结果 + 诊断。
#[derive(Debug, Clone, Default)]
pub struct HookConfigLoad {
    /// 成功解析的配置。
    pub config: HooksConfig,
    /// 被跳过的条目 / 宽松解析发现的问题。
    pub diagnostics: Vec<HookConfigDiagnostic>,
}

impl HookConfigLoad {
    /// 是否没有任何可执行 hook。
    pub fn is_empty(&self) -> bool {
        self.config.is_empty()
    }
}

/// 配置诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookConfigDiagnostic {
    /// 关联事件（能定位时）。
    pub event: Option<HookEvent>,
    /// 稳定诊断代码。
    pub code: String,
    /// JSON 字段路径，无法定位时为空串。
    pub path: String,
    /// 人类可读原因。
    pub message: String,
}

impl HookConfigDiagnostic {
    /// 构造诊断。默认代码为 `hook_config_invalid`，默认路径为空串。
    pub(crate) fn new(event: Option<HookEvent>, message: impl Into<String>) -> Self {
        Self {
            event,
            code: INVALID_CONFIG.to_string(),
            path: String::new(),
            message: message.into(),
        }
    }

    /// 覆盖代码。
    pub(crate) fn with_code(mut self, code: &'static str) -> Self {
        self.code = code.to_string();
        self
    }

    /// 覆盖路径。
    pub(crate) fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self
    }

    /// 从配置错误构造诊断。
    pub(crate) fn from_error(event: Option<HookEvent>, error: &HookConfigError) -> Self {
        Self {
            event,
            code: error.code.to_string(),
            path: error.path.clone(),
            message: error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests;
