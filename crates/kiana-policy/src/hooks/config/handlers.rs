use std::time::Duration;

use serde_json::{Map, Value};
use url::Url;

use crate::hooks::error::HookConfigError;
use crate::hooks::event::HookEvent;
use crate::hooks::if_condition::{IfCondition, IfConditionError, event_supports_if};
use crate::hooks::prompt::{DEFAULT_PROMPT_TIMEOUT, PromptHookConfig};
use crate::hooks::ssrf;

use super::diagnostics::{unknown_handler_type, validate_fields};
use super::{
    CommandHookConfig, DEFAULT_COMMAND_TIMEOUT, DEFAULT_HTTP_TIMEOUT, HookEnforcement,
    HookFailurePolicy, HookHandlerConfig, HttpHookConfig, INVALID_CONFIG, INVALID_TYPE,
};

/// 配置允许的最大 timeout（秒），防止误写成毫秒（例如 30000 秒）把会话挂住。
const MAX_HOOK_TIMEOUT: Duration = Duration::from_secs(3600);

const INVALID_IF: &str = "hook_config_invalid_if";
const UNSUPPORTED_IF_CONTENT: &str = "hook_if_content_unsupported";
const INVALID_PROMPT: &str = "hook_config_invalid_prompt";
const INVALID_TIMEOUT: &str = "hook_config_invalid_timeout";
const UNSUPPORTED_FIELD: &str = "hook_config_unsupported_field";
const COMMON_FIELDS: [&str; 8] = [
    "type",
    "timeout",
    "if",
    "once",
    "statusMessage",
    "enforcement",
    "onFailure",
    "on_failure",
];

pub(crate) fn parse_handler(
    value: &Value,
    event: HookEvent,
    base_path: &str,
) -> Result<HookHandlerConfig, HookConfigError> {
    let object = value.as_object().ok_or_else(|| {
        HookConfigError::new(
            base_path,
            INVALID_TYPE,
            "A hook needs an object. Use an object such as {\"type\": \"command\", \"command\": \"echo ready\"}.",
        )
    })?;
    let kind = match object.get("type") {
        None => "command",
        Some(Value::String(kind)) => kind.as_str(),
        Some(_) => {
            return Err(HookConfigError::new(
                format!("{base_path}.type"),
                INVALID_TYPE,
                "`type` needs a string. Use \"command\", \"http\", or \"prompt\".",
            ));
        }
    };
    match kind {
        "command" => parse_command(object, event, base_path),
        "http" => parse_http(object, event, base_path),
        "prompt" => parse_prompt(object, event, base_path),
        other => Err(unknown_handler_type(other, format!("{base_path}.type"))),
    }
}

fn parse_command(
    object: &Map<String, Value>,
    event: HookEvent,
    base_path: &str,
) -> Result<HookHandlerConfig, HookConfigError> {
    validate_fields(
        object,
        base_path,
        "a command hook",
        COMMON_FIELDS
            .into_iter()
            .chain(["command", "async", "asyncRewake"]),
    )?;
    let command = object
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .ok_or_else(|| {
            HookConfigError::new(
                format!("{base_path}.command"),
                INVALID_CONFIG,
                "A command hook needs a non-empty command string. Add a field such as `\"command\": \"echo ready\"`.",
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
    let (enforcement, on_failure) = parse_failure_options(object, base_path)?;
    Ok(HookHandlerConfig::Command(CommandHookConfig {
        command: command.to_string(),
        timeout,
        is_async: is_async || async_rewake,
        if_condition,
        once,
        status_message,
        async_rewake,
        enforcement,
        on_failure,
    }))
}

fn parse_http(
    object: &Map<String, Value>,
    event: HookEvent,
    base_path: &str,
) -> Result<HookHandlerConfig, HookConfigError> {
    validate_http_options(object, base_path)?;
    validate_fields(
        object,
        base_path,
        "an HTTP hook",
        COMMON_FIELDS
            .into_iter()
            .chain(["url", "headers", "allowedEnvVars", "allowed_env_vars"]),
    )?;
    let url = object
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| {
            HookConfigError::new(
                format!("{base_path}.url"),
                INVALID_CONFIG,
                "An HTTP hook needs a URL string. Add a field such as `\"url\": \"https://example.com/hook\"`.",
            )
        })?;
    let parsed: Url = ssrf::validate_url(url).map_err(|error| {
        HookConfigError::new(
            format!("{base_path}.url"),
            INVALID_CONFIG,
            format!(
                "The HTTP hook URL was rejected. {error}. Use a permitted HTTP or HTTPS endpoint."
            ),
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
    let if_condition = parse_if_condition(object, event, base_path)?;
    let once = parse_optional_bool(object, "once", base_path)?;
    let status_message =
        parse_optional_string(object, "statusMessage", base_path)?.map(str::to_owned);
    let (enforcement, on_failure) = parse_failure_options(object, base_path)?;
    Ok(HookHandlerConfig::Http(HttpHookConfig {
        url: parsed.to_string(),
        headers,
        allowed_env_vars,
        timeout,
        if_condition,
        once,
        status_message,
        enforcement,
        on_failure,
    }))
}

fn validate_http_options(
    object: &Map<String, Value>,
    base_path: &str,
) -> Result<(), HookConfigError> {
    for field in ["async", "asyncRewake"] {
        if object.contains_key(field) {
            return Err(HookConfigError::new(
                format!("{base_path}.{field}"),
                UNSUPPORTED_FIELD,
                format!(
                    "HTTP hooks run synchronously and do not support `{field}`. Remove `{field}` to enable this hook."
                ),
            ));
        }
    }
    for (field, fix) in [
        (
            "if",
            "Use a condition string such as \"Bash(echo:*)\" or omit `if` to run without a filter.",
        ),
        ("once", "Use `true` or `false`, or omit `once`."),
        (
            "statusMessage",
            "Use a string such as \"Checking policy\" or omit `statusMessage`.",
        ),
    ] {
        if matches!(object.get(field), Some(Value::Null)) {
            return Err(HookConfigError::new(
                format!("{base_path}.{field}"),
                INVALID_TYPE,
                format!("An HTTP hook's `{field}` field cannot be null. {fix}"),
            ));
        }
    }
    Ok(())
}

fn parse_prompt(
    object: &Map<String, Value>,
    event: HookEvent,
    base_path: &str,
) -> Result<HookHandlerConfig, HookConfigError> {
    validate_fields(
        object,
        base_path,
        "a prompt hook",
        COMMON_FIELDS.into_iter().chain(["prompt", "model"]),
    )?;
    let prompt = object
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|prompt| !prompt.trim().is_empty())
        .ok_or_else(|| {
            HookConfigError::new(
                format!("{base_path}.prompt"),
                INVALID_PROMPT,
                "A prompt hook needs a non-empty prompt string. Add a field such as `\"prompt\": \"Check the input\"`.",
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
    let (enforcement, on_failure) = parse_failure_options(object, base_path)?;
    Ok(HookHandlerConfig::Prompt(PromptHookConfig {
        prompt: prompt.to_string(),
        timeout,
        model,
        if_condition,
        once,
        status_message,
        enforcement,
        on_failure,
    }))
}

fn parse_failure_options(
    object: &Map<String, Value>,
    base_path: &str,
) -> Result<(HookEnforcement, HookFailurePolicy), HookConfigError> {
    let enforcement = match parse_optional_string(object, "enforcement", base_path)? {
        None | Some("advisory" | "Advisory") => HookEnforcement::Advisory,
        Some("enforcing" | "Enforcing") => HookEnforcement::Enforcing,
        Some(_) => {
            return Err(HookConfigError::new(
                format!("{base_path}.enforcement"),
                INVALID_CONFIG,
                "`enforcement` must be advisory or enforcing",
            ));
        }
    };
    let primary = parse_failure_policy(object, "on_failure", base_path)?;
    let alias = parse_failure_policy(object, "onFailure", base_path)?;
    if let (Some(primary), Some(alias)) = (primary, alias)
        && primary != alias
    {
        return Err(HookConfigError::new(
            format!("{base_path}.on_failure"),
            INVALID_CONFIG,
            "`on_failure` and `onFailure` must agree when both are present",
        ));
    }
    Ok((enforcement, primary.or(alias).unwrap_or_default()))
}

fn parse_failure_policy(
    object: &Map<String, Value>,
    field: &str,
    base_path: &str,
) -> Result<Option<HookFailurePolicy>, HookConfigError> {
    match parse_optional_string(object, field, base_path)? {
        None => Ok(None),
        Some("warn" | "Warn") => Ok(Some(HookFailurePolicy::Warn)),
        Some("block" | "Block") => Ok(Some(HookFailurePolicy::Block)),
        Some(_) => Err(HookConfigError::new(
            format!("{base_path}.{field}"),
            INVALID_CONFIG,
            format!("`{field}` must be warn or block"),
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
            "This event does not support `if`. Move this hook to PreToolUse, PostToolUse, PostToolUseFailure, or PermissionRequest.",
        ));
    }
    let condition = IfCondition::parse(text).map_err(|error| {
        let fix = match &error {
            IfConditionError::UnknownTool(_) => {
                "Use a supported tool name such as Bash, Edit, Read, or mcp__<server>__<tool>."
            }
            _ => "Use a tool name such as \"Bash\" or a condition such as \"Bash(echo:*)\".",
        };
        HookConfigError::new(
            format!("{base_path}.if"),
            INVALID_IF,
            format!("{error}. {fix}"),
        )
    })?;
    if condition.content().is_some() && !condition.supports_content() {
        return Err(HookConfigError::new(
            format!("{base_path}.if"),
            UNSUPPORTED_IF_CONTENT,
            format!(
                "Tool {:?} does not support content matching in `if`. Remove the parentheses and use the tool name alone.",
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
            format!("`{field}` needs a boolean. Use `true` or `false` without quotes."),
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
            format!("`{field}` needs a string. Put its value in double quotes."),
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
            "`timeout` is a number of seconds. Use a number such as 30 without quotes.",
        ));
    };
    if !seconds.is_finite() || seconds <= 0.0 {
        return Err(HookConfigError::new(
            path,
            INVALID_TIMEOUT,
            "`timeout` must be greater than zero. Use a number of seconds such as 30.",
        ));
    }
    if seconds > MAX_HOOK_TIMEOUT.as_secs_f64() {
        let max = MAX_HOOK_TIMEOUT.as_secs();
        let converted = seconds / 1000.0;
        let fix = if converted <= MAX_HOOK_TIMEOUT.as_secs_f64() {
            format!("If you meant milliseconds, use `\"timeout\": {converted}`.")
        } else {
            format!("Use at most `\"timeout\": {max}`.")
        };
        return Err(HookConfigError::new(
            path,
            INVALID_TIMEOUT,
            format!("`timeout` is in seconds and cannot exceed {max}. You entered {value}. {fix}"),
        ));
    }
    Ok(Duration::from_secs_f64(seconds))
}
