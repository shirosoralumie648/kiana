//! Checks configuration sources without writing settings or exposing their values.

use std::path::Path;
use std::sync::Arc;

use kiana_config::models::config_file::{
    ModelConfig, format_models_error_with_location, read_models_json,
};
use kiana_config::settings::audit::{self, AuditStatus};
use kiana_config::settings::layers::{ConfigLayerSource, ConfigLayers, ConfigPaths};
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::storage::{
    InMemorySettingsStorage, SettingsStorage, SettingsStorageError,
};
use kiana_config::settings::watch::{HeartbeatStatus, inspect_heartbeat};
use kiana_config::settings::{
    ConfigLayerView, SettingsError, SettingsManager, SettingsManagerCreateOptions, SettingsScope,
};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_core::text::strip_bom;
use serde_json::Value;

mod inactive;
pub use inactive::inactive_settings_check;

use super::{CONFIG_AUDIT_CHECK, CONFIG_WATCH_CHECK, Check, one_line};

/// 单个配置文件的探测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigFileState {
    /// 文件不存在（可选配置，使用默认值）。
    Missing,
    /// 存在且按运行期语义解析成功。
    Parsed,
    /// 存在但读取失败。
    Unreadable(String),
    /// 存在但无法解析/加载。
    Invalid(String),
}

/// 把配置文件状态映射成检查项。解析失败是 `FAIL`：运行期该文件会被忽略，用户以为生效的
/// 设置实际没有生效。
pub fn evaluate_config_file(name: &'static str, path: &Path, state: &ConfigFileState) -> Check {
    match state {
        ConfigFileState::Missing => Check::ok(
            name,
            format!("{} (not present; defaults apply)", path.display()),
        ),
        ConfigFileState::Parsed => {
            Check::ok(name, format!("{} (parsed successfully)", path.display()))
        }
        ConfigFileState::Unreadable(error) => Check::fail(
            name,
            format!("{} (unreadable: {})", path.display(), one_line(error)),
            "check file permissions and re-run `kiana doctor`",
        ),
        ConfigFileState::Invalid(error) => Check::fail(
            name,
            format!(
                "{} (invalid: {})",
                path.display(),
                one_line(&sanitize_error_text(error))
            ),
            "fix the file contents; the running process ignores this file until it loads",
        ),
    }
}

// ---------------------------------------------------------------------------
// 错误文案脱敏
// ---------------------------------------------------------------------------
//
// 加载器会把底层错误原文带上来，其中两处会回显文件内容：
// - `kiana_json` 的 V8 兼容错误带 10 个 code unit 的 excerpt（`Unexpected token 'x',
//   "<原文>"... is not valid JSON`）；
// - serde 的 `invalid type: string "<值>"` 会打印字符串值。
//
// `settings.json` / `models.json` 可能含有 MCP 环境变量、`apiKey` 等凭据，doctor 的输出
// 只保留错误类别与位置。迁移错误更是把顶层值直接拼进文案（`... in {rendered}`），统一
// 替换成固定描述。

/// 逐行脱敏错误文案（加载器可能返回多行文案，例如 models.json 的 schema 错误）。
pub(super) fn sanitize_error_text(text: &str) -> String {
    text.lines()
        .map(sanitize_error_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn sanitize_error_line(line: &str) -> String {
    if line.contains("Cannot use 'in' operator") {
        return "settings root is not a JSON object".to_string();
    }
    if let Some(summary) = json_syntax_summary(line) {
        return summary;
    }
    redact_serde_string_values(line)
}

/// 把 V8 风格的 JSON 语法错误压缩成「类别 + 位置」，丢掉引用的原文片段。
fn json_syntax_summary(line: &str) -> Option<String> {
    let kind = if line.contains("Unexpected end of JSON input") {
        "unexpected end of input"
    } else if line.contains("Unexpected number") {
        "unexpected number"
    } else if line.contains("Unexpected string") {
        "unexpected string"
    } else if line.contains("is not valid JSON") {
        "invalid JSON text"
    } else {
        return None;
    };
    Some(match extract_position_suffix(line) {
        Some(position) => format!("JSON syntax error: {kind} at {position}"),
        None => match extract_line_column_suffix(line) {
            Some(location) => format!("JSON syntax error: {kind} {location}"),
            None => format!("JSON syntax error: {kind}"),
        },
    })
}

/// 抽出 V8 的位置后缀 `N (line L column C)`；只接受数字与固定单词，确保 excerpt 不会
/// 顺着后缀混进报告。
fn extract_position_suffix(line: &str) -> Option<&str> {
    let start = line.find(" at position ")? + " at position ".len();
    let suffix = line[start..].trim_end();
    if !suffix.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let safe = suffix
        .chars()
        .all(|ch| ch.is_ascii_digit() || ch == ' ' || "linecolumn()".contains(ch));
    safe.then_some(suffix)
}

/// 抽出 ` (line L column C)` 后缀（空输入/少括号等没有 `at position` 的解析错误）。
fn extract_line_column_suffix(line: &str) -> Option<&str> {
    let start = line.rfind(" (line ")?;
    let suffix = &line[start + 1..];
    let rest = suffix.strip_prefix("(line ")?;
    let mut parts = rest.split(' ');
    let line_number = parts.next()?;
    let column_keyword = parts.next()?;
    let column_number = parts.next()?.strip_suffix(')')?;
    if column_keyword != "column"
        || !line_number.chars().all(|ch| ch.is_ascii_digit())
        || !column_number.chars().all(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    Some(suffix)
}

/// 把 serde 文案里的字符串值（Debug 输出，引号已转义）替换成省略号。
fn redact_serde_string_values(line: &str) -> String {
    const NEEDLE: &str = "string \"";
    let mut output = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(index) = rest.find(NEEDLE) {
        output.push_str(&rest[..index]);
        output.push_str(NEEDLE);
        let after = &rest[index + NEEDLE.len()..];
        let mut escaped = false;
        let mut end = None;
        for (offset, ch) in after.char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                end = Some(offset);
                break;
            }
        }
        let Some(end) = end else {
            // 没有闭合引号：保守地丢掉剩余内容。
            return output;
        };
        output.push('…');
        output.push('"');
        rest = &after[end + 1..];
    }
    output.push_str(rest);
    output
}

// ---------------------------------------------------------------------------
// settings.json：位置、可解析性与 sessionDir
// ---------------------------------------------------------------------------

/// settings 两个作用域与生效的 `sessionDir`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsProbe {
    /// 全局 `<agentDir>/settings.json`。
    pub global: ConfigFileState,
    /// 项目 `<cwd>/.kiana/settings.json`。
    pub project: ConfigFileState,
    /// Whether the project and local settings participate in resolution.
    pub project_trusted: bool,
    /// 合并后的 `sessionDir`（已展开 `~`）；未设置时为 `None`。
    pub session_dir: Option<String>,
}

/// 只读探测两个 settings 文件。
///
/// 不调用 `SettingsManager::create*`：那条路径会创建 proper-lockfile 锁目录。这里把文件
/// 内容预置进 [`InMemorySettingsStorage`]，再走 `from_storage_with_options`，从而复用
/// `js_parse` → 迁移 → 宽松反序列化的真实语义，同时不写盘。
pub fn probe_settings(agent_dir: &Path, cwd: &Path) -> SettingsProbe {
    probe_settings_and_layers(agent_dir, cwd, SettingsLoadPolicy::default()).0
}

pub(super) fn probe_settings_and_layers(
    agent_dir: &Path,
    cwd: &Path,
    policy: SettingsLoadPolicy,
) -> (SettingsProbe, ConfigLayers) {
    if policy.skip_user_project_local {
        let (layers, _) =
            ConfigLayers::load_standard_filtered(cwd, ConfigLayerSource::is_policy_source);
        let session_dir = layers.resolve().ok().and_then(|settings| {
            settings
                .value()
                .get("sessionDir")?
                .as_str()
                .map(kiana_core::config::expand_tilde_path)
        });
        return (
            SettingsProbe {
                global: ConfigFileState::Missing,
                project: ConfigFileState::Missing,
                project_trusted: false,
                session_dir,
            },
            layers,
        );
    }
    let global_read = read_text_file(&agent_dir.join("settings.json"));
    let project_read = read_text_file(&cwd.join(".kiana").join("settings.json"));
    let trust_store = ProjectTrustStore::new(&agent_dir.to_string_lossy());
    let project_trusted = matches!(trust_store.get(&cwd.to_string_lossy()), Ok(Some(true)));

    let storage = InMemorySettingsStorage::new();
    if let Ok(Some(content)) = &global_read {
        let _ = seed_storage(&storage, SettingsScope::Global, content);
    }
    if project_trusted && let Ok(Some(content)) = &project_read {
        let _ = seed_storage(&storage, SettingsScope::Project, content);
    }
    let manager = SettingsManager::from_storage_with_options(
        Arc::new(storage),
        SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        },
    );
    let errors = manager.drain_errors();
    let mut project = classify_settings_read(&project_read, &errors, SettingsScope::Project);
    // Report malformed JSON for support even when trust excludes the file from settings.
    if !project_trusted
        && let Ok(Some(content)) = &project_read
        && !content.is_empty()
        && let Err(error) = kiana_json::parse(&strip_bom(content))
    {
        project = ConfigFileState::Invalid(sanitize_error_text(&error.message));
    }

    let (file_layers, _) = ConfigLayers::load_standard_filtered(cwd, |source| {
        source.is_policy_source() || (project_trusted && source == ConfigLayerSource::Local)
    });
    let layers = file_layers
        .layers()
        .iter()
        .cloned()
        .fold(manager.config_layers(), ConfigLayers::with_layer);

    (
        SettingsProbe {
            global: classify_settings_read(&global_read, &errors, SettingsScope::Global),
            project,
            project_trusted,
            session_dir: manager.get_session_dir(),
        },
        layers,
    )
}

fn seed_storage(
    storage: &InMemorySettingsStorage,
    scope: SettingsScope,
    content: &str,
) -> Result<(), SettingsStorageError> {
    let seed = content.to_string();
    storage.with_lock(scope, &mut |_| Ok(Some(seed.clone())))
}

fn classify_settings_read(
    read: &Result<Option<String>, String>,
    errors: &[SettingsError],
    scope: SettingsScope,
) -> ConfigFileState {
    match read {
        Err(error) => ConfigFileState::Unreadable(error.clone()),
        Ok(None) => ConfigFileState::Missing,
        Ok(Some(_)) => match errors.iter().find(|error| error.scope == scope) {
            Some(error) => ConfigFileState::Invalid(sanitize_error_text(&error.error)),
            None => ConfigFileState::Parsed,
        },
    }
}

fn read_text_file(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read(path) {
        // Node 的 `readFileSync(path, "utf8")` 对非法 UTF-8 使用替换字符。
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

// ---------------------------------------------------------------------------
// models.json
// ---------------------------------------------------------------------------

/// models.json 的探测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelsState {
    /// 文件不存在。
    Missing,
    /// 解析成功，值为自定义 provider 数量。
    Loaded(usize),
    /// 读取或解析失败。
    Invalid(String),
}

/// 映射 models.json 状态。配置损坏是 `FAIL`：`ModelRuntime` 会退回内置目录，用户配置的
/// provider 全部消失。
pub fn evaluate_models(path: &Path, state: &ModelsState) -> Check {
    match state {
        ModelsState::Missing => Check::ok(
            "models",
            format!("{} (not present; built-in catalog applies)", path.display()),
        ),
        ModelsState::Loaded(0) => Check::ok(
            "models",
            format!("{} (parsed; no custom providers)", path.display()),
        ),
        ModelsState::Loaded(count) => Check::ok(
            "models",
            format!(
                "{} (parsed; {} custom provider{})",
                path.display(),
                count,
                if *count == 1 { "" } else { "s" }
            ),
        ),
        ModelsState::Invalid(error) => Check::fail(
            "models",
            format!(
                "{} (invalid: {})",
                path.display(),
                one_line(&sanitize_error_text(error))
            ),
            "fix models.json (JSONC: comments and trailing commas are allowed) and re-run",
        ),
    }
}

pub(super) async fn probe_models(path: &Path) -> ModelsState {
    let document = match read_models_json(path).await {
        Ok(None) => return ModelsState::Missing,
        Ok(Some(document)) => document,
        Err(error) => return ModelsState::Invalid(sanitize_error_text(&error)),
    };
    let diagnostics = ModelConfig::validate_overlay_document(&document);
    if !diagnostics.is_empty() {
        let messages = diagnostics
            .iter()
            .take(3)
            .map(|diagnostic| {
                format!(
                    "  - {}: {}",
                    overlay_diagnostic_path(&diagnostic.location, &diagnostic.message),
                    diagnostic.message
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let error = format!(
            "Invalid models.json schema:\n{messages}\n\nFile: {}",
            path.display()
        );
        return ModelsState::Invalid(sanitize_error_text(&format_models_error_with_location(
            &error,
        )));
    }
    let providers = document
        .get("providers")
        .and_then(Value::as_object)
        .map_or(0, serde_json::Map::len);
    ModelsState::Loaded(providers)
}

fn overlay_diagnostic_path(location: &str, message: &str) -> String {
    let mut path = location
        .replace("[\"", ".")
        .replace("\"]", "")
        .replace('[', ".")
        .replace(']', "");
    if let Some((field, _)) = message.split_once(": ")
        && !field.is_empty()
        && !field.contains(' ')
        && field != "root"
    {
        path.push('.');
        path.push_str(field);
    }
    path
}

// ---------------------------------------------------------------------------
// auth.json（绝不输出凭据内容）
// ---------------------------------------------------------------------------

/// auth.json 的探测结果。变体里不保存任何凭据值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthState {
    /// 文件不存在。
    Missing,
    /// 文件为空或只有空白。
    Empty,
    /// 合法对象；值为非空（非 `null`）的 provider 条目数量。
    Configured(usize),
    /// 存在但不是 JSON 对象。
    Invalid,
    /// 存在但读取失败。
    Unreadable(String),
}

/// 映射 auth.json 状态。详情只包含路径与条目数量，不包含任何键值。
pub fn evaluate_auth(path: &Path, state: &AuthState) -> Check {
    match state {
        // A clean install and an unauthenticated local endpoint don't need
        // an auth file. A present but empty file can indicate a failed setup.
        AuthState::Missing => Check::ok(
            "auth",
            format!(
                "{} (未保存渠道密钥，可用 /login 配置或使用免密渠道)",
                path.display()
            ),
        ),
        AuthState::Empty | AuthState::Configured(0) => Check::warn(
            "auth",
            format!("{} (no provider credentials configured)", path.display()),
            "configure a provider API key (environment variable or auth.json); \
             run `kiana auth check --provider <name>` to verify",
        ),
        AuthState::Configured(count) => Check::ok(
            "auth",
            format!(
                "{} ({} provider entr{} configured; values not shown)",
                path.display(),
                count,
                if *count == 1 { "y" } else { "ies" }
            ),
        ),
        AuthState::Invalid => Check::fail(
            "auth",
            format!(
                "{} (not a JSON object; credentials cannot be loaded)",
                path.display()
            ),
            "fix or remove auth.json, then configure credentials again",
        ),
        AuthState::Unreadable(error) => Check::fail(
            "auth",
            format!("{} (unreadable: {})", path.display(), one_line(error)),
            "check file permissions",
        ),
    }
}

pub(super) fn probe_auth(path: &Path) -> AuthState {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return AuthState::Missing,
        Err(error) => return AuthState::Unreadable(error.to_string()),
    };
    let content = String::from_utf8_lossy(&bytes);
    if content.trim().is_empty() {
        return AuthState::Empty;
    }
    match kiana_json::parse(&strip_bom(&content)) {
        // 只计数，不保留值：报告与 Debug 输出都不应出现凭据。
        Ok(Value::Object(entries)) => {
            AuthState::Configured(entries.values().filter(|value| !value.is_null()).count())
        }
        Ok(_) | Err(_) => AuthState::Invalid,
    }
}

// ---------------------------------------------------------------------------
// 会话目录、磁盘与日志
// ---------------------------------------------------------------------------
/// Missing and empty directories are expected before the first session.
/// Keep showing the diagnosis if the directory can't be inspected.
fn no_session_history(agent_dir: &Path) -> bool {
    let root = super::non_empty_env(super::ENV_SESSION_DIR)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| agent_dir.join("sessions"));
    match std::fs::read_dir(root) {
        Ok(mut entries) => entries.next().is_none(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Configuration diagnostics included in the report's config section.
pub fn collect_config_checks(agent_dir: &Path) -> Vec<Check> {
    let mut checks = Vec::with_capacity(2);
    let audit = audit::inspect(agent_dir);
    checks.push(match audit.status {
        AuditStatus::Ok => Check::ok(CONFIG_AUDIT_CHECK, audit.detail),
        AuditStatus::Warn => Check::warn(
            CONFIG_AUDIT_CHECK,
            audit.detail,
            format!(
                "inspect the audit log at {}",
                audit::audit_path(agent_dir).display()
            ),
        ),
    });

    let heartbeat = inspect_heartbeat(agent_dir);
    checks.push(match heartbeat.status {
        HeartbeatStatus::Running => Check::ok(CONFIG_WATCH_CHECK, heartbeat.detail),
        HeartbeatStatus::Unavailable if no_session_history(agent_dir) => {
            Check::ok(CONFIG_WATCH_CHECK, "尚未运行会话，首次启动后检查配置监听")
        }
        HeartbeatStatus::Stale | HeartbeatStatus::Malformed | HeartbeatStatus::Unavailable => {
            Check::warn(
                CONFIG_WATCH_CHECK,
                heartbeat.detail,
                "start a session to refresh the config watcher",
            )
        }
    });

    checks
}

/// 收集当前工作目录的只读配置层级视图。
pub fn collect_config_layers(cwd: &Path) -> ConfigLayerView {
    ConfigLayerView::collect(cwd)
}

pub fn collect_config_layers_with_policy(
    agent_dir: &Path,
    cwd: &Path,
    policy: SettingsLoadPolicy,
) -> ConfigLayerView {
    ConfigLayerView::collect_with_policy(
        cwd,
        &ConfigPaths {
            user_settings: agent_dir.join("settings.json"),
            ..ConfigPaths::default()
        },
        policy,
    )
}
