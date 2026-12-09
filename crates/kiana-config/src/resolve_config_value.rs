//! Configuration value templates and explicit, asynchronous credential helpers.
//!
//! `$NAME` and `${NAME}` read environment variables. `$$` and `$!` escape the
//! leading character. A `!` prefix requests a helper. Only callers with
//! trusted source information can run helpers, through the async API.

use std::time::Duration;

use indexmap::IndexMap;
use tokio_util::sync::CancellationToken;

use crate::settings::layers::ConfigLayerSource;

mod command;

pub use command::clear_config_value_cache;

/// A scoped environment for templates, checked before the process environment.
pub type ConfigEnv = IndexMap<String, String>;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// Controls helper execution using provenance established by the configuration loader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandExecutionPolicy {
    source: Option<ConfigLayerSource>,
    timeout: Duration,
}

impl Default for CommandExecutionPolicy {
    fn default() -> Self {
        Self {
            source: None,
            timeout: COMMAND_TIMEOUT,
        }
    }
}

impl CommandExecutionPolicy {
    /// Enable helpers only for User, Managed, or Enterprise configuration.
    pub fn for_source(source: ConfigLayerSource) -> Self {
        let source = matches!(
            source,
            ConfigLayerSource::User | ConfigLayerSource::Managed | ConfigLayerSource::Enterprise
        )
        .then_some(source);
        Self {
            source,
            ..Self::default()
        }
    }

    /// Tighten the time limit without exceeding the built-in maximum.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.min(COMMAND_TIMEOUT);
        self
    }

    pub(crate) fn allows_commands(self) -> bool {
        self.source.is_some()
    }
}

/// 模板片段。
///
/// TS: `type TemplatePart = { type: "literal"; value: string } | { type: "env"; name: string }`。
#[derive(Debug, Clone, PartialEq, Eq)]
enum TemplatePart {
    /// 字面量（相邻字面量已合并）。
    Literal { value: String },
    /// 环境变量引用。
    Env { name: String },
}

/// 配置值引用。
///
/// TS: `type ConfigValueReference = { type: "command"; command: string } | { type: "template"; parts: TemplatePart[] }`。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ConfigValueReference {
    /// 命令。
    Command,
    /// 模板。
    Template { parts: Vec<TemplatePart> },
}

/// 追加一个字面量片段；空串忽略，最后一段已是字面量时拼接。
///
/// TS: `appendLiteral(parts, value)`。
fn append_literal(parts: &mut Vec<TemplatePart>, value: &str) {
    if value.is_empty() {
        return;
    }
    if let Some(TemplatePart::Literal { value: previous }) = parts.last_mut() {
        previous.push_str(value);
        return;
    }
    parts.push(TemplatePart::Literal {
        value: value.to_string(),
    });
}

/// `ENV_VAR_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/` 的等价物。
fn is_env_var_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(first) = bytes.first() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || *first == b'_') {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// `ENV_VAR_NAME_PREFIX_RE = /^[A-Za-z_][A-Za-z0-9_]*/` 的等价物：返回匹配到的前缀。
fn env_var_name_prefix(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let first = *bytes.first()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut end = 1;
    while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        end += 1;
    }
    Some(&text[..end])
}

/// `parseConfigValueTemplate(config)` 的逐字符状态机。
///
/// 所有下标都是 UTF-8 字节下标；因为只搜索/切分 ASCII（`$`、`{`、`}`）位置，UTF-8 与
/// JS 的 UTF-16 索引在这些边界上等价。
fn parse_config_value_template(config: &str) -> Vec<TemplatePart> {
    let mut parts: Vec<TemplatePart> = Vec::new();
    let mut index = 0usize;
    let bytes = config.as_bytes();

    while index < config.len() {
        let Some(relative) = config[index..].find('$') else {
            append_literal(&mut parts, &config[index..]);
            break;
        };
        let dollar_index = index + relative;
        append_literal(&mut parts, &config[index..dollar_index]);

        match bytes.get(dollar_index + 1).copied() {
            Some(b'$') | Some(b'!') => {
                // `$$` / `$!`：转义成字面量，并把转义后的字符当作普通字面量合并。
                append_literal(&mut parts, &config[dollar_index + 1..dollar_index + 2]);
                index = dollar_index + 2;
            }
            Some(b'{') => {
                // `${...}` 以**第一个** `}` 结束，不处理嵌套；名字仍须匹配
                // `[A-Za-z_][A-Za-z0-9_]*`，否则整段（含花括号）原样作为字面量。
                let Some(end_relative) = config[dollar_index + 2..].find('}') else {
                    // 未闭合的 `${`：只把 `$` 字面化，`{` 留给下一轮按普通字面量追加。
                    append_literal(&mut parts, "$");
                    index = dollar_index + 1;
                    continue;
                };
                let end_index = dollar_index + 2 + end_relative;
                let name = &config[dollar_index + 2..end_index];
                if is_env_var_name(name) {
                    parts.push(TemplatePart::Env {
                        name: name.to_string(),
                    });
                } else {
                    // 非法名字：`${...}` 整段按字面量保留（含花括号）。
                    append_literal(&mut parts, &config[dollar_index..=end_index]);
                }
                index = end_index + 1;
            }
            _ => {
                // `$` 后既不是转义也不是 `{`：按 `$NAME` 尝试读取名字前缀；失败
                // （裸 `$`、`$1`、`$变量` 等）时只把 `$` 当字面量，从下一个字符继续扫描。
                if let Some(name) = env_var_name_prefix(&config[dollar_index + 1..]) {
                    parts.push(TemplatePart::Env {
                        name: name.to_string(),
                    });
                    index = dollar_index + 1 + name.len();
                    continue;
                }
                append_literal(&mut parts, "$");
                index = dollar_index + 1;
            }
        }
    }

    parts
}

/// `parseConfigValueReference(config)`。
fn parse_config_value_reference(config: &str) -> ConfigValueReference {
    if config.starts_with('!') {
        return ConfigValueReference::Command;
    }
    ConfigValueReference::Template {
        parts: parse_config_value_template(config),
    }
}

/// `resolveEnvConfigValue(name, env)`：`env?.[name] || process.env[name] || undefined`
/// （空串视为缺失）。
fn resolve_env_config_value(name: &str, env: Option<&ConfigEnv>) -> Option<String> {
    env.and_then(|map| map.get(name))
        .filter(|value| !value.is_empty())
        .cloned()
        .or_else(|| std::env::var(name).ok().filter(|value| !value.is_empty()))
}

/// `getTemplateEnvVarNames(parts)`：按出现顺序去重。
fn template_env_var_names(parts: &[TemplatePart]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for part in parts {
        if let TemplatePart::Env { name } = part
            && !names.contains(name)
        {
            names.push(name.clone());
        }
    }
    names
}

/// `resolveTemplate(parts, env)`：顺序拼接；任一环境变量缺失 → 整个 `None`。
///
/// 空配置串（零个 part）得到 `Some("")` 而不是 `None`；字面量部分本身不会失败。
fn resolve_template(parts: &[TemplatePart], env: Option<&ConfigEnv>) -> Option<String> {
    let mut resolved = String::new();
    for part in parts {
        match part {
            TemplatePart::Literal { value } => resolved.push_str(value),
            TemplatePart::Env { name } => {
                let value = resolve_env_config_value(name, env)?;
                resolved.push_str(&value);
            }
        }
    }
    Some(resolved)
}

/// JS `String.prototype.trim()` 的空白集合。
///
/// ES 的 `TrimString` 去掉 WhiteSpace（`\t \v \f space NBSP ZWNBSP` + Unicode `Zs`）与
/// LineTerminator（U+000A、U+000D、U+2028、U+2029）。注意 U+0085（NEL）**不是** JS 空白，
/// 而 Rust 的 `char::is_whitespace` 认为它是，因此不能直接用 `str::trim`。
fn is_js_trim_char(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `String.prototype.trim()` 的等价物。
fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_trim_char)
}

/// `getConfigValueEnvVarName(config)`：模板且恰好一个 part 且是 env → 名字；否则 `None`。
///
/// 因此 `"$FOO"`、`"${FOO}"` 返回 `Some("FOO")`；`"$FOO$BAR"`、带字面量的
/// `"x$FOO"`、命令以及纯字面量都返回 `None`。
pub fn get_config_value_env_var_name(config: &str) -> Option<String> {
    match parse_config_value_reference(config) {
        ConfigValueReference::Command => None,
        ConfigValueReference::Template { parts } => match parts.as_slice() {
            [TemplatePart::Env { name }] => Some(name.clone()),
            _ => None,
        },
    }
}

/// `getConfigValueEnvVarNames(config)`：模板 → 按出现顺序去重的 env 名字；命令 → 空表。
///
/// 转义（`$$`、`$!`）与非法 `${...}` 都是字面量，不计入名字；重复名字只保留第一次
/// 出现的位置。
pub fn get_config_value_env_var_names(config: &str) -> Vec<String> {
    match parse_config_value_reference(config) {
        ConfigValueReference::Command => Vec::new(),
        ConfigValueReference::Template { parts } => template_env_var_names(&parts),
    }
}

/// `getMissingConfigValueEnvVarNames(config, env)`：过滤掉已解析到（非空）的名字。
///
/// 返回顺序与 [`get_config_value_env_var_names`] 一致。`env` 中命中空串会回退到进程
/// 环境，两层都取不到非空值才算缺失。
pub fn get_missing_config_value_env_var_names(
    config: &str,
    env: Option<&ConfigEnv>,
) -> Vec<String> {
    get_config_value_env_var_names(config)
        .into_iter()
        .filter(|name| resolve_env_config_value(name, env).is_none())
        .collect()
}

/// `isCommandConfigValue(config)`。
///
/// 只检查首字符是否为 `!`（与 `parse_config_value_reference` 的唯一判据一致），不校验
/// 命令内容或可执行性。`"$!x"` 以 `$` 开头，是模板转义，不是命令。
pub fn is_command_config_value(config: &str) -> bool {
    matches!(
        parse_config_value_reference(config),
        ConfigValueReference::Command
    )
}

/// `isConfigValueConfigured(config, env)`：缺失列表为空（命令恒为 `true`）。
///
/// 命令恒为 `true`（即使执行会失败或超时）；纯字面量也为 `true`；只有模板缺少至少
/// 一个非空环境变量时为 `false`。
pub fn is_config_value_configured(config: &str, env: Option<&ConfigEnv>) -> bool {
    get_missing_config_value_env_var_names(config, env).is_empty()
}

/// Resolve literals and environment templates without executing commands.
pub fn resolve_config_value(config: &str, env: Option<&ConfigEnv>) -> Option<String> {
    match parse_config_value_reference(config) {
        ConfigValueReference::Command => None,
        ConfigValueReference::Template { parts } => resolve_template(&parts, env),
    }
}

/// Resolve a literal, environment template, or explicitly authorized helper.
///
/// Helpers use an absolute executable path and literal arguments. The template
/// environment is not inherited by helper processes.
pub async fn resolve_config_value_async(
    config: &str,
    env: Option<&ConfigEnv>,
    policy: CommandExecutionPolicy,
    cancellation: Option<&CancellationToken>,
) -> Option<String> {
    resolve_config_value_helper(
        config,
        "configuration value",
        env,
        policy,
        cancellation,
        true,
    )
    .await
    .ok()
}

/// `resolveConfigValueOrThrow` 的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValueError {
    /// 命令执行失败或没有返回非空值。
    ShellCommand {
        /// 描述前缀（如 `API key for provider "x"`）。
        description: String,
        /// 进程退出码（若可用）。
        exit_code: Option<i32>,
        /// 固定诊断文本，不包含子进程输出。
        stderr: String,
    },
    /// `Failed to resolve ${description} from environment variable: ${name}`。
    EnvironmentVariable {
        /// 描述前缀。
        description: String,
        /// 缺失的环境变量名。
        name: String,
    },
    /// `Failed to resolve ${description} from environment variables: ${name1}, ${name2}`。
    EnvironmentVariables {
        /// 描述前缀。
        description: String,
        /// 缺失的环境变量名（按出现顺序）。
        names: Vec<String>,
    },
    /// 兜底：`Failed to resolve ${description}`。
    Unresolved {
        /// 描述前缀。
        description: String,
    },
}

impl std::fmt::Display for ConfigValueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigValueError::ShellCommand {
                description,
                exit_code,
                stderr,
            } => {
                write!(
                    formatter,
                    "Failed to resolve {description} from shell command: <command>"
                )?;
                if let Some(exit_code) = exit_code {
                    write!(formatter, " (exit code {exit_code})")?;
                }
                if !stderr.is_empty() {
                    write!(formatter, ": {stderr}")?;
                }
                Ok(())
            }
            ConfigValueError::EnvironmentVariable { description, name } => write!(
                formatter,
                "Failed to resolve {description} from environment variable: {name}"
            ),
            ConfigValueError::EnvironmentVariables { description, names } => write!(
                formatter,
                "Failed to resolve {description} from environment variables: {}",
                names.join(", ")
            ),
            ConfigValueError::Unresolved { description } => {
                write!(formatter, "Failed to resolve {description}")
            }
        }
    }
}

impl std::error::Error for ConfigValueError {}

/// Resolve a literal or template. Sources without provenance cannot run helpers.
pub fn resolve_config_value_or_throw(
    config: &str,
    description: &str,
    env: Option<&ConfigEnv>,
) -> Result<String, ConfigValueError> {
    if is_command_config_value(config) {
        return Err(command_denied(description));
    }
    resolve_config_value(config, env).ok_or_else(|| template_error(config, description, env))
}

/// Resolve a configuration value asynchronously with explicit helper provenance.
pub async fn resolve_config_value_or_error_async(
    config: &str,
    description: &str,
    env: Option<&ConfigEnv>,
    policy: CommandExecutionPolicy,
    cancellation: Option<&CancellationToken>,
) -> Result<String, ConfigValueError> {
    resolve_config_value_helper(config, description, env, policy, cancellation, false).await
}

async fn resolve_config_value_helper(
    config: &str,
    description: &str,
    env: Option<&ConfigEnv>,
    policy: CommandExecutionPolicy,
    cancellation: Option<&CancellationToken>,
    cache_success: bool,
) -> Result<String, ConfigValueError> {
    let Some(command) = config.strip_prefix('!') else {
        return resolve_config_value_or_throw(config, description, env);
    };
    let Some(source) = policy.source else {
        return Err(command_denied(description));
    };
    command::execute(command, source, policy.timeout, cancellation, cache_success)
        .await
        .map_err(|failure| ConfigValueError::ShellCommand {
            description: description.to_owned(),
            exit_code: failure.exit_code,
            stderr: failure.message.to_owned(),
        })
}

fn command_denied(description: &str) -> ConfigValueError {
    ConfigValueError::ShellCommand {
        description: description.to_owned(),
        exit_code: None,
        stderr: "command execution requires a trusted source and asynchronous resolution"
            .to_owned(),
    }
}

fn template_error(config: &str, description: &str, env: Option<&ConfigEnv>) -> ConfigValueError {
    let description = description.to_owned();
    let names = get_missing_config_value_env_var_names(config, env);
    match names.as_slice() {
        [] => ConfigValueError::Unresolved { description },
        [name] => ConfigValueError::EnvironmentVariable {
            description,
            name: name.clone(),
        },
        _ => ConfigValueError::EnvironmentVariables { description, names },
    }
}

/// [`resolve_config_value_or_throw`] 的 Rust 风格别名。
///
/// 行为完全等价（一行转发）的别名。
pub fn resolve_config_value_or_error(
    config: &str,
    description: &str,
    env: Option<&ConfigEnv>,
) -> Result<String, ConfigValueError> {
    resolve_config_value_or_throw(config, description, env)
}

/// `resolveHeaders(headers, env)`：逐项解析，**只保留非空值**；结果为空 → `None`。
///
/// 输入 `None` → `None`。
///
/// 每个值都经 [`resolve_config_value`]；命令、缺少环境变量或空值会被丢弃。
/// 输出保持输入的键顺序（`IndexMap`）。输入空映射或全部条目被丢弃 → `None`。
pub fn resolve_headers(
    headers: Option<&IndexMap<String, String>>,
    env: Option<&ConfigEnv>,
) -> Option<IndexMap<String, String>> {
    let headers = headers?;
    let mut resolved = IndexMap::new();
    for (key, value) in headers {
        if let Some(resolved_value) = resolve_config_value(value, env)
            && !resolved_value.is_empty()
        {
            resolved.insert(key.clone(), resolved_value);
        }
    }
    if resolved.is_empty() {
        None
    } else {
        Some(resolved)
    }
}

/// `resolveHeadersOrThrow(headers, description, env)`。
///
/// 输入 `None` → `Ok(None)`；逐项错误描述是 `${description} header "${key}"`；
/// 结果为空对象 → `Ok(None)`（空串值会保留，因为 `OrThrow` 要么抛错要么返回非 undefined）。
///
/// 每个 header 用 [`resolve_config_value_or_throw`] 解析并保持输入顺序。
pub fn resolve_headers_or_throw(
    headers: Option<&IndexMap<String, String>>,
    description: &str,
    env: Option<&ConfigEnv>,
) -> Result<Option<IndexMap<String, String>>, ConfigValueError> {
    let Some(headers) = headers else {
        return Ok(None);
    };
    let mut resolved = IndexMap::new();
    for (key, value) in headers {
        let resolved_value =
            resolve_config_value_or_throw(value, &format!("{description} header \"{key}\""), env)?;
        resolved.insert(key.clone(), resolved_value);
    }
    if resolved.is_empty() {
        Ok(None)
    } else {
        Ok(Some(resolved))
    }
}

/// Resolve headers using the same source and cancellation policy as their containing config.
pub async fn resolve_headers_or_error_async(
    headers: Option<&IndexMap<String, String>>,
    description: &str,
    env: Option<&ConfigEnv>,
    policy: CommandExecutionPolicy,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<IndexMap<String, String>>, ConfigValueError> {
    let Some(headers) = headers.filter(|headers| !headers.is_empty()) else {
        return Ok(None);
    };
    let mut resolved = IndexMap::with_capacity(headers.len());
    for (key, value) in headers {
        let value = resolve_config_value_or_error_async(
            value,
            &format!("{description} header \"{key}\""),
            env,
            policy,
            cancellation,
        )
        .await?;
        resolved.insert(key.clone(), value);
    }
    Ok(Some(resolved))
}
