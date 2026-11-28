//! Hooks 配置模型与宽松解析。
//!
//! 配置形态：`{ Event: [{ matcher, hooks: [...] }] }`。解析是**按条目宽松**的：
//! 未知事件、非法 matcher、非法 handler 都会生成诊断并跳过该条目，其它条目照常
//! 加载。这样用户 settings 里一个坏 hook 不会让整个会话失去全部 hooks。

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value};
use url::Url;

use crate::error::HookConfigError;
use crate::event::HookEvent;
use crate::if_condition::{IfCondition, event_supports_if};
use crate::matcher::HookMatcher;
use crate::prompt::{DEFAULT_PROMPT_TIMEOUT, PromptHookConfig};
use crate::ssrf;

/// Command hook 默认超时（秒）。
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// HTTP hook 默认超时（秒）。
pub const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// 配置允许的最大 timeout（秒），防止误写成毫秒（例如 30000 秒）把会话挂住。
const MAX_HOOK_TIMEOUT: Duration = Duration::from_secs(3600);

const INVALID_CONFIG: &str = "hook_config_invalid";
const INVALID_TYPE: &str = "hook_config_invalid_type";
const INVALID_IF: &str = "hook_config_invalid_if";
const UNSUPPORTED_IF_CONTENT: &str = "hook_if_content_unsupported";
const INVALID_PROMPT: &str = "hook_config_invalid_prompt";
const INVALID_TIMEOUT: &str = "hook_config_invalid_timeout";

/// Command handler 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandHookConfig {
    /// shell 命令（`/bin/sh -c` / Windows `cmd /C`）。
    pub command: String,
    /// 超时；默认 [`DEFAULT_COMMAND_TIMEOUT`]。
    pub timeout: Duration,
    /// `true` 时后台执行，结果只进审计，不参与本轮决策。
    pub is_async: bool,
    /// 可选的 `if` 条件，只在 PreToolUse、PostToolUse、PostToolUseFailure 和
    /// PermissionRequest 上合法。
    pub if_condition: Option<IfCondition>,
    /// 该 hook 只执行一次（生命周期在 S3 实现）。
    pub once: bool,
    /// 执行中的状态文案。
    pub status_message: Option<String>,
    /// 异步执行结束后若 hook 需要模型继续，唤醒本轮，隐含 `is_async = true`。
    pub async_rewake: bool,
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
}

/// 单个 handler。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookHandlerConfig {
    /// 本地命令。
    Command(CommandHookConfig),
    /// HTTP POST。
    Http(HttpHookConfig),
    /// Prompt 配置，目前只在解析层存在，执行在 S9 实现。
    Prompt(PromptHookConfig),
}

impl HookHandlerConfig {
    /// `if` 条件；HTTP handler 没有该字段。
    pub fn if_condition(&self) -> Option<&IfCondition> {
        match self {
            Self::Command(hook) => hook.if_condition.as_ref(),
            Self::Prompt(hook) => hook.if_condition.as_ref(),
            Self::Http(_) => None,
        }
    }

    /// 是否只运行一次；HTTP handler 没有该字段。
    pub fn once(&self) -> bool {
        match self {
            Self::Command(hook) => hook.once,
            Self::Prompt(hook) => hook.once,
            Self::Http(_) => false,
        }
    }

    /// 执行中的状态文案；HTTP handler 没有该字段。
    pub fn status_message(&self) -> Option<&str> {
        match self {
            Self::Command(hook) => hook.status_message.as_deref(),
            Self::Prompt(hook) => hook.status_message.as_deref(),
            Self::Http(_) => None,
        }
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
                load.diagnostics.push(
                    HookConfigDiagnostic::new(None, "hooks must be an object keyed by event name")
                        .with_path("hooks"),
                );
            }
            return load;
        };

        for (name, groups_value) in object {
            let Some(event) = HookEvent::from_name(name) else {
                load.diagnostics.push(
                    HookConfigDiagnostic::new(
                        None,
                        format!("unknown hook event {name:?}; entry ignored"),
                    )
                    .with_path(format!("hooks.{name}")),
                );
                continue;
            };
            let Some(groups) = groups_value.as_array() else {
                load.diagnostics.push(
                    HookConfigDiagnostic::new(
                        Some(event),
                        "event hooks must be an array; entry ignored",
                    )
                    .with_path(format!("hooks.{}", event.as_str())),
                );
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
        let object = value.as_object().ok_or_else(|| {
            HookConfigError::new(
                "hooks",
                INVALID_CONFIG,
                "hooks must be an object keyed by event name",
            )
        })?;

        for (name, groups_value) in object {
            let event = HookEvent::from_name(name).ok_or_else(|| {
                HookConfigError::new(
                    format!("hooks.{name}"),
                    INVALID_CONFIG,
                    format!("unknown hook event {name:?}"),
                )
            })?;
            let groups = groups_value.as_array().ok_or_else(|| {
                HookConfigError::new(
                    format!("hooks.{}", event.as_str()),
                    INVALID_CONFIG,
                    "event hooks must be an array",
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
            message: error.message.clone(),
        }
    }
}

fn parse_group_at(
    event: HookEvent,
    group_index: usize,
    value: &Value,
    errors: &mut Vec<HookConfigError>,
) -> Option<HookMatcherGroup> {
    let base_path = format!("hooks.{}.{}", event.as_str(), group_index);
    let Some(object) = value.as_object() else {
        errors.push(HookConfigError::new(
            base_path,
            INVALID_CONFIG,
            "matcher group must be an object",
        ));
        return None;
    };

    let matcher = match object.get("matcher") {
        None | Some(Value::Null) => None,
        Some(Value::String(pattern)) => match HookMatcher::compile(Some(pattern)) {
            Ok(matcher) => Some(matcher),
            Err(error) => {
                errors.push(HookConfigError::new(
                    format!("{base_path}.matcher"),
                    INVALID_CONFIG,
                    format!("invalid matcher: {error}"),
                ));
                return None;
            }
        },
        Some(_) => {
            errors.push(HookConfigError::new(
                format!("{base_path}.matcher"),
                INVALID_TYPE,
                "matcher must be a string",
            ));
            return None;
        }
    };

    let Some(hooks_value) = object.get("hooks") else {
        errors.push(HookConfigError::new(
            format!("{base_path}.hooks"),
            INVALID_CONFIG,
            "matcher group is missing `hooks`",
        ));
        return None;
    };
    let Some(hooks_array) = hooks_value.as_array() else {
        errors.push(HookConfigError::new(
            format!("{base_path}.hooks"),
            INVALID_CONFIG,
            "`hooks` must be an array",
        ));
        return None;
    };

    let mut hooks = Vec::new();
    for (index, hook_value) in hooks_array.iter().enumerate() {
        match parse_handler(hook_value, event, &format!("{base_path}.hooks.{index}")) {
            Ok(handler) => hooks.push(handler),
            Err(error) => errors.push(error),
        }
    }

    if hooks.is_empty() {
        return None;
    }
    Some(HookMatcherGroup { matcher, hooks })
}

fn parse_handler(
    value: &Value,
    event: HookEvent,
    base_path: &str,
) -> Result<HookHandlerConfig, HookConfigError> {
    let object = value
        .as_object()
        .ok_or_else(|| HookConfigError::new(base_path, INVALID_TYPE, "hook must be an object"))?;
    let kind = match object.get("type") {
        None => "command",
        Some(Value::String(kind)) => kind.as_str(),
        Some(_) => {
            return Err(HookConfigError::new(
                format!("{base_path}.type"),
                INVALID_TYPE,
                "`type` must be a string",
            ));
        }
    };
    match kind {
        "command" => {
            let command = object
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|command| !command.is_empty())
                .ok_or_else(|| {
                    HookConfigError::new(
                        format!("{base_path}.command"),
                        INVALID_CONFIG,
                        "command hook requires a non-empty `command`",
                    )
                })?;
            let timeout = parse_timeout(
                object.get("timeout"),
                DEFAULT_COMMAND_TIMEOUT,
                &format!("{base_path}.timeout"),
            )?;
            let is_async = parse_optional_bool(object, "async", base_path)?;
            let if_condition = parse_if_condition(object, event, base_path)?;
            let once = parse_optional_bool(object, "once", base_path)?;
            let status_message =
                parse_optional_string(object, "statusMessage", base_path)?.map(str::to_owned);
            let async_rewake = parse_optional_bool(object, "asyncRewake", base_path)?;
            Ok(HookHandlerConfig::Command(CommandHookConfig {
                command: command.to_string(),
                timeout,
                is_async: is_async || async_rewake,
                if_condition,
                once,
                status_message,
                async_rewake,
            }))
        }
        "http" => {
            // HTTP 暂不支持 `if`、`once` 和 `statusMessage`，遇到这些字段时直接忽略。
            let url = object
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .ok_or_else(|| {
                    HookConfigError::new(
                        format!("{base_path}.url"),
                        INVALID_CONFIG,
                        "http hook requires a non-empty `url`",
                    )
                })?;
            let parsed: Url = ssrf::validate_url(url).map_err(|error| {
                HookConfigError::new(
                    format!("{base_path}.url"),
                    INVALID_CONFIG,
                    format!("invalid http url: {error}"),
                )
            })?;

            let headers = parse_headers(object.get("headers")).map_err(|message| {
                HookConfigError::new(format!("{base_path}.headers"), INVALID_TYPE, message)
            })?;
            let allowed_env_vars = parse_allowed_env_vars(object).map_err(|message| {
                HookConfigError::new(format!("{base_path}.allowedEnvVars"), INVALID_TYPE, message)
            })?;
            let timeout = parse_timeout(
                object.get("timeout"),
                DEFAULT_HTTP_TIMEOUT,
                &format!("{base_path}.timeout"),
            )?;
            Ok(HookHandlerConfig::Http(HttpHookConfig {
                url: parsed.to_string(),
                headers,
                allowed_env_vars,
                timeout,
            }))
        }
        "prompt" => {
            let prompt = object
                .get("prompt")
                .and_then(Value::as_str)
                .filter(|prompt| !prompt.trim().is_empty())
                .ok_or_else(|| {
                    HookConfigError::new(
                        format!("{base_path}.prompt"),
                        INVALID_PROMPT,
                        "prompt hook requires a non-empty `prompt` string",
                    )
                })?;
            let timeout = parse_timeout(
                object.get("timeout"),
                DEFAULT_PROMPT_TIMEOUT,
                &format!("{base_path}.timeout"),
            )?;
            let model = parse_optional_string(object, "model", base_path)?.map(str::to_owned);
            let if_condition = parse_if_condition(object, event, base_path)?;
            let once = parse_optional_bool(object, "once", base_path)?;
            let status_message =
                parse_optional_string(object, "statusMessage", base_path)?.map(str::to_owned);
            Ok(HookHandlerConfig::Prompt(PromptHookConfig {
                prompt: prompt.to_string(),
                timeout,
                model,
                if_condition,
                once,
                status_message,
            }))
        }
        other => Err(HookConfigError::new(
            format!("{base_path}.type"),
            INVALID_CONFIG,
            format!("unsupported hook type {other:?}"),
        )),
    }
}

fn parse_if_condition(
    object: &Map<String, Value>,
    event: HookEvent,
    base_path: &str,
) -> Result<Option<IfCondition>, HookConfigError> {
    let Some(text) = parse_optional_string(object, "if", base_path)? else {
        return Ok(None);
    };
    if !event_supports_if(event) {
        return Err(HookConfigError::new(
            format!("{base_path}.if"),
            INVALID_IF,
            "`if` is only supported on PreToolUse, PostToolUse, PostToolUseFailure and PermissionRequest",
        ));
    }
    let condition = IfCondition::parse(text).map_err(|error| {
        HookConfigError::new(format!("{base_path}.if"), INVALID_IF, error.to_string())
    })?;
    if condition.content().is_some() && !condition.supports_content() {
        return Err(HookConfigError::new(
            format!("{base_path}.if"),
            UNSUPPORTED_IF_CONTENT,
            format!(
                "tool {:?} does not support content matching in `if`; use a tool-name-only condition",
                condition.tool_name()
            ),
        ));
    }
    Ok(Some(condition))
}

fn parse_optional_bool(
    object: &Map<String, Value>,
    field: &str,
    base_path: &str,
) -> Result<bool, HookConfigError> {
    match object.get(field) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(HookConfigError::new(
            format!("{base_path}.{field}"),
            INVALID_TYPE,
            format!("`{field}` must be a boolean"),
        )),
    }
}

fn parse_optional_string<'a>(
    object: &'a Map<String, Value>,
    field: &str,
    base_path: &str,
) -> Result<Option<&'a str>, HookConfigError> {
    match object.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(HookConfigError::new(
            format!("{base_path}.{field}"),
            INVALID_TYPE,
            format!("`{field}` must be a string"),
        )),
    }
}

fn parse_headers(value: Option<&Value>) -> Result<Vec<(String, String)>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let object = value
        .as_object()
        .ok_or_else(|| "`headers` must be an object of string values".to_string())?;
    let mut headers = Vec::with_capacity(object.len());
    for (name, value) in object {
        let value = value
            .as_str()
            .ok_or_else(|| format!("header {name:?} must be a string"))?;
        headers.push((name.clone(), value.to_string()));
    }
    Ok(headers)
}

fn parse_allowed_env_vars(object: &serde_json::Map<String, Value>) -> Result<Vec<String>, String> {
    let value = object
        .get("allowedEnvVars")
        .or_else(|| object.get("allowed_env_vars"));
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = value
        .as_array()
        .ok_or_else(|| "`allowedEnvVars` must be an array of strings".to_string())?;
    let mut names = Vec::with_capacity(array.len());
    for name in array {
        let name = name
            .as_str()
            .ok_or_else(|| "`allowedEnvVars` entries must be strings".to_string())?;
        names.push(name.to_string());
    }
    Ok(names)
}

fn parse_timeout(
    value: Option<&Value>,
    default: Duration,
    path: &str,
) -> Result<Duration, HookConfigError> {
    let Some(value) = value else {
        return Ok(default);
    };
    if value.is_null() {
        return Ok(default);
    }
    let Some(seconds) = value.as_f64() else {
        return Err(HookConfigError::new(
            path,
            INVALID_TIMEOUT,
            "`timeout` must be a number of seconds",
        ));
    };
    if !seconds.is_finite() || seconds <= 0.0 {
        return Err(HookConfigError::new(
            path,
            INVALID_TIMEOUT,
            "`timeout` must be a positive number of seconds",
        ));
    }
    if seconds > MAX_HOOK_TIMEOUT.as_secs_f64() {
        return Err(HookConfigError::new(
            path,
            INVALID_TIMEOUT,
            format!(
                "`timeout` must be at most {} seconds",
                MAX_HOOK_TIMEOUT.as_secs()
            ),
        ));
    }
    Ok(Duration::from_secs_f64(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_command_and_http_handlers() {
        let load = HooksConfig::from_value(&json!({
            "PreToolUse": [{
                "matcher": "bash|write",
                "hooks": [
                    {"type": "command", "command": "guard.sh", "timeout": 5, "async": true},
                    {"type": "http", "url": "http://127.0.0.1:8080/hook",
                     "headers": {"Authorization": "Bearer $TOKEN"},
                     "allowedEnvVars": ["TOKEN"]}
                ]
            }]
        }));
        assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
        let groups = load.config.event_groups(HookEvent::PreToolUse);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].matcher.as_ref().unwrap().matches(Some("bash")));
        assert_eq!(groups[0].hooks.len(), 2);
        match &groups[0].hooks[0] {
            HookHandlerConfig::Command(command) => {
                assert_eq!(command.command, "guard.sh");
                assert_eq!(command.timeout, Duration::from_secs(5));
                assert!(command.is_async);
            }
            other => panic!("unexpected handler: {other:?}"),
        }
        match &groups[0].hooks[1] {
            HookHandlerConfig::Http(http) => {
                assert_eq!(http.allowed_env_vars, vec!["TOKEN"]);
                assert_eq!(http.timeout, DEFAULT_HTTP_TIMEOUT);
            }
            other => panic!("unexpected handler: {other:?}"),
        }
    }

    #[test]
    fn defaults_type_to_command_and_timeout_to_30s() {
        let load = HooksConfig::from_value(&json!({
            "Stop": [{"hooks": [{"command": "notify"}]}]
        }));
        assert!(load.diagnostics.is_empty());
        let group = &load.config.event_groups(HookEvent::Stop)[0];
        match &group.hooks[0] {
            HookHandlerConfig::Command(command) => {
                assert_eq!(command.timeout, DEFAULT_COMMAND_TIMEOUT);
                assert!(!command.is_async);
            }
            other => panic!("unexpected handler: {other:?}"),
        }
    }

    #[test]
    fn bad_entries_are_skipped_with_diagnostics() {
        let load = HooksConfig::from_value(&json!({
            "NotAnEvent": [],
            "PreToolUse": [
                {"matcher": "([", "hooks": [{"command": "never"}]},
                {"matcher": 3, "hooks": [{"command": "never"}]},
                {"hooks": [{"type": "mystery"}, {"command": ""}, {"command": "ok"}]}
            ]
        }));
        assert_eq!(load.config.event_groups(HookEvent::PreToolUse).len(), 1);
        let group = &load.config.event_groups(HookEvent::PreToolUse)[0];
        assert_eq!(group.hooks.len(), 1);
        assert!(load.diagnostics.len() >= 4, "{:?}", load.diagnostics);
    }

    #[test]
    fn http_url_is_validated_at_load_time() {
        for url in [
            "file:///etc/passwd",
            "http://169.254.169.254/latest",
            "http://10.0.0.1/hook",
        ] {
            let load = HooksConfig::from_value(&json!({
                "SessionStart": [{"hooks": [{"type": "http", "url": url}]}]
            }));
            assert!(
                load.config.event_groups(HookEvent::SessionStart).is_empty(),
                "{url} should be rejected"
            );
            assert!(!load.diagnostics.is_empty());
        }
    }

    #[test]
    fn timeout_must_be_positive_and_bounded() {
        let load = HooksConfig::from_value(&json!({
            "Stop": [{"hooks": [
                {"command": "a", "timeout": 0},
                {"command": "b", "timeout": -1},
                {"command": "c", "timeout": 4000},
                {"command": "d", "timeout": "30"}
            ]}]
        }));
        assert!(load.config.event_groups(HookEvent::Stop).is_empty());
        // 4 条无效 handler + 1 条“组内没有有效 hook”。
        assert!(load.diagnostics.len() >= 4, "{:?}", load.diagnostics);
    }

    #[test]
    fn from_settings_reads_hooks_key() {
        let load = HooksConfig::from_settings(&json!({
            "model": "x",
            "hooks": {"SessionEnd": [{"hooks": [{"command": "cleanup"}]}]}
        }));
        assert_eq!(load.config.event_groups(HookEvent::SessionEnd).len(), 1);
    }
}
