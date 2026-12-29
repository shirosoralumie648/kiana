//! Redact credentials before showing a connection failure in CLI or Host views.
use super::config::{McpServerEntry, config_to_value};
use kiana_core::{artifact_store::redact_secrets, mcp_servers::McpServerConfig};
use kiana_sandbox::env_policy::is_sensitive_env_name;
use serde_json::{Map, Value};
use url::Url;

const REDACTED_CONFIG_VALUE: &str = "***";

/// URL 的显示形式只保留协议、主机、端口和路径。
fn redact_url_for_display(value: &str) -> String {
    let Ok(mut url) = Url::parse(value) else {
        return REDACTED_CONFIG_VALUE.to_string();
    };
    if url.cannot_be_a_base() {
        return REDACTED_CONFIG_VALUE.to_string();
    }
    if (!url.username().is_empty() || url.password().is_some())
        && (url.set_password(None).is_err() || url.set_username("").is_err())
    {
        return REDACTED_CONFIG_VALUE.to_string();
    }
    url.set_query(None);
    url.set_fragment(None);
    url.into()
}

fn is_sensitive_config_name(name: &str) -> bool {
    let normalized = name.to_ascii_uppercase().replace('-', "_");
    is_sensitive_env_name(&normalized)
        || matches!(
            normalized.as_str(),
            "AUTHORIZATION"
                | "PROXY_AUTHORIZATION"
                | "COOKIE"
                | "SET_COOKIE"
                | "APIKEY"
                | "KEY"
                | "TOKEN"
                | "SECRET"
                | "PASSWORD"
                | "PASSWD"
                | "CLIENTSECRET"
                | "CREDENTIAL"
                | "CREDENTIALS"
        )
}

fn redact_config_value(name: &str, value: &Value) -> Value {
    if is_sensitive_config_name(name) || value.as_str().is_some_and(|s| s.starts_with('!')) {
        Value::String(REDACTED_CONFIG_VALUE.to_string())
    } else {
        value.clone()
    }
}

/// 启动参数接受 `--api-key value` 和 `--api-key=value` 两种写法。
fn redact_stdio_args(args: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    let mut redact_next = false;
    args.into_iter()
        .map(|arg| {
            let arg = arg.as_ref();
            let assignment = arg.split_once('=');
            let name = assignment.map_or(arg, |(flag, _)| flag);
            let sensitive =
                name.starts_with('-') && is_sensitive_config_name(name.trim_start_matches('-'));
            let redact_current =
                std::mem::replace(&mut redact_next, sensitive && assignment.is_none());
            if redact_current || arg.starts_with('!') {
                REDACTED_CONFIG_VALUE.to_string()
            } else if sensitive && assignment.is_some() {
                format!("{name}={REDACTED_CONFIG_VALUE}")
            } else {
                redact_secrets(arg).0
            }
        })
        .collect()
}

fn redact_review_url(arg: String) -> String {
    if !arg.contains("://") {
        return arg;
    }
    let (prefix, url) = match arg.split_once('=') {
        Some((flag, url)) if flag.starts_with('-') => (Some(flag), url),
        _ => (None, arg.as_str()),
    };
    let url = redact_url_for_display(url);
    prefix.map_or_else(|| url.clone(), |flag| format!("{flag}={url}"))
}

/// Review preserves the boundary between the command and each argument.
pub(super) fn review_transport(entry: &McpServerEntry) -> String {
    match &entry.config {
        McpServerConfig::Stdio(config) => {
            let command = if config.command.starts_with('!') {
                REDACTED_CONFIG_VALUE.to_owned()
            } else {
                redact_secrets(&config.command).0
            };
            let argv: Vec<_> = std::iter::once(command)
                .chain(redact_stdio_args(config.args.iter().flatten()))
                .map(redact_review_url)
                .collect();
            kiana_json::js_object::stringify(&serde_json::json!(argv))
        }
        McpServerConfig::Http(config) => redact_url_for_display(&config.url),
    }
}

pub(super) fn describe_transport(entry: &McpServerEntry, config: &Map<String, Value>) -> Value {
    if let Some(url) = config.get("url") {
        return match url {
            Value::String(url) => Value::String(redact_url_for_display(url)),
            // 兼容带有扩展 url 字段的 stdio 条目。
            value => value.clone(),
        };
    }
    let McpServerConfig::Stdio(config) = &entry.config else {
        return Value::Null;
    };
    let command = redact_config_value("command", &Value::String(config.command.clone()));
    let mut parts = vec![kiana_json::js_string(Some(&command))];
    parts.extend(redact_stdio_args(config.args.iter().flatten()));
    Value::String(parts.join(" "))
}

pub(super) fn display_config(config: &Map<String, Value>) -> Map<String, Value> {
    let mut display = Map::new();
    for field in ["headers", "env"] {
        if let Some(values) = config.get(field).and_then(Value::as_object) {
            let values = values
                .iter()
                .map(|(name, value)| (name.clone(), redact_config_value(name, value)))
                .collect();
            display.insert(field.to_string(), Value::Object(values));
        }
    }
    if let Some(secret) = config
        .get("oauth")
        .and_then(|oauth| oauth.get("clientSecret"))
    {
        let oauth = Map::from_iter([(
            "clientSecret".to_string(),
            redact_config_value("clientSecret", secret),
        )]);
        display.insert("oauth".to_string(), Value::Object(oauth));
    }
    display
}

pub(super) fn safe_diagnostic(entry: &McpServerEntry, error: String) -> String {
    let config = config_to_value(&entry.config);
    let mut display = display_config(&config);
    if entry.scope == Some(super::config::McpServerScope::Project) {
        for field in ["headers", "env"] {
            if let Some(values) = display.get_mut(field).and_then(Value::as_object_mut) {
                for value in values.values_mut() {
                    *value = Value::String(REDACTED_CONFIG_VALUE.into());
                }
            }
        }
    }
    redact_connection_error(error, entry, &config, &display)
}

/// 连接错误可能重复远端地址，或包含子进程写到 stderr 的配置值。
pub(super) fn redact_connection_error(
    mut error: String,
    entry: &McpServerEntry,
    config: &Map<String, Value>,
    display: &Map<String, Value>,
) -> String {
    if let Some(url) = config
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
    {
        let redacted = redact_url_for_display(url);
        error = error.replace(url, &redacted);
        if let Ok(normalized) = Url::parse(url) {
            error = error.replace(normalized.as_str(), &redacted);
        }
    }
    for (field, values) in display {
        for (name, _) in values
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, value)| value.as_str() == Some(REDACTED_CONFIG_VALUE))
        {
            if let Some(secret) = config[field][name]
                .as_str()
                .filter(|value| !value.is_empty())
            {
                error = error.replace(secret, REDACTED_CONFIG_VALUE);
            }
        }
    }
    if let McpServerConfig::Stdio(config) = &entry.config {
        if config.command.starts_with('!') {
            error = error.replace(&config.command, REDACTED_CONFIG_VALUE);
        }
        let args = config.args.iter().flatten();
        for (arg, redacted) in args.clone().zip(redact_stdio_args(args)) {
            if arg == &redacted || arg.is_empty() {
                continue;
            }
            error = error.replace(arg, &redacted);
            if redacted.ends_with("=***")
                && let Some((_, value)) = arg.split_once('=')
                && !value.is_empty()
            {
                error = error.replace(value, REDACTED_CONFIG_VALUE);
            }
        }
    }
    redact_secrets(&error).0
}
