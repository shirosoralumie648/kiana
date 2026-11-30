//! `kiana doctor`：只读的环境自检。
//!
//! TS 源：无。TS 参照实现没有总诊断命令（见 `docs/guide/troubleshooting.md`）；本模块是
//! Kiana Native 新增的用户支持入口。
//!
//! # 为什么是只读的
//!
//! 用户通常在“已经出问题”的时候运行本命令，此时任何写盘都可能扩大故障面：迁移会改写旧
//! 文件、`SettingsManager::create*` 会为外部可改的 `settings.json` 加锁、日志初始化会创建
//! 日志目录。因此 `doctor` 在 [`crate::app::main`] 中于迁移、设置加载与日志初始化
//! **之前**短路，并且：
//!
//! - 设置与模型检查沿用运行期的加载语义（`SettingsManager` + `InMemorySettingsStorage`、
//!   `ModelConfig::load`），不加文件锁、不写回；
//! - 配置层级视图用 [`ConfigLayerView`] 从只读文件句柄加载原始配置，用于计算层级指纹
//!   与报告严格诊断；
//! - 会话目录与日志目录的可写性用 `access(2)` 判断，不创建探针文件；
//! - 磁盘余量用 `statvfs(2)` 读取；
//! - 沙箱检查复用会话的解析器与后端探测，只用于报告实际执行策略。
//!
//! # 隐私
//!
//! `auth.json` 的值只用于计数与判断“是否配置”，**从不进入**报告、日志或错误文案；
//! 解析失败也只报告“不是合法 JSON”，不携带原始输入片段。`crashes.json` 只报告条数，
//! 不读取或打印记录内容。`settings.json` / `models.json` 的加载错误原文可能引用文件
//! 片段（V8 的 excerpt、serde 的字符串值），报告只保留错误类别、字段路径与位置
//! （见 [`sanitize_error_text`]）。
//!
//! `doctor --env` 只快照进程环境，并从注册表读取常量默认值。它掩码敏感值，转义控制字符。
//!
//! # 判定与退出码
//!
//! 每项检查是 [`CheckStatus`] 之一：`OK`、`WARN`、`FAIL`。`WARN` 表示功能可用但有风险
//! （例如没有配置 provider 凭据、没有启用沙箱），`FAIL` 表示按当前配置运行会失败或必然
//! 报错（例如 `settings.json` 无法解析、策略要求沙箱但后端不可用）。只有 `FAIL` 影响
//! 退出码：全部 `OK`/`WARN` 为 0，任一 `FAIL` 为 1。
//!
//! 所有判定逻辑都抽成不触碰文件系统与终端的纯函数，便于在 CI 上单测；真正的探测（读文件、
//! 探测沙箱后端、调用 `statvfs`）集中在 `probe_*` 函数里。

use std::collections::BTreeMap;
use std::ffi::CString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_config::logging;
use kiana_config::models::config_file::ModelConfig;
use kiana_config::settings::SettingsScope;
use kiana_config::settings::audit::{self, AuditStatus};
use kiana_config::settings::env::EnvSnapshot;
use kiana_config::settings::env_registry::{EnvClass, env_internal_family, env_registry};
use kiana_config::settings::layers::{ConfigLayerSource, ConfigLayers};
use kiana_config::settings::storage::{
    InMemorySettingsStorage, SettingsStorage, SettingsStorageError,
};
use kiana_config::settings::watch::{HeartbeatStatus, inspect_heartbeat};
use kiana_config::settings::{
    ConfigLayerView, DiagnosticKind, SettingsError, SettingsManager, SettingsManagerCreateOptions,
};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_core::config::{ENV_SESSION_DIR, expand_tilde_path, get_agent_dir};
use kiana_core::text::strip_bom;
use kiana_permissions::{PermissionEngine, PermissionFlags, PermissionMode};
use kiana_resources::crash_log::crash_log_path;
use kiana_session::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolveInputs, SandboxResolveSource,
    SandboxSessionOverride, SandboxStatus, resolve_sandbox,
};
use serde_json::{Value, json};

use crate::cli::{CliResult, Output};

pub use kiana_core::doctor::{
    Check, CheckStatus, Summary, exit_code, summarize, summary_has_failure,
};

/// 磁盘余量的告警阈值：低于 1 GiB 时给出 `WARN`。
pub const MIN_FREE_DISK_BYTES: u64 = 1024 * 1024 * 1024;

const CONFIG_AUDIT_CHECK: &str = "config.audit";
const CONFIG_WATCH_CHECK: &str = "config.watch";

/// 渲染配置层级块。空视图返回空串，块末尾不带换行。
pub fn render_config_layers(view: &ConfigLayerView) -> String {
    if view.layers().is_empty() {
        return String::new();
    }

    let mut block = String::from("Config layers (low to high precedence):\n");
    for layer in view.layers() {
        let path = layer.path.as_deref().map(Path::to_string_lossy);
        block.push_str(&format!(
            "  {} path={} exists={} keys={} fingerprint={} strict={} applied={}\n",
            layer.source.as_str(),
            path.as_deref().unwrap_or("-"),
            layer.exists,
            layer.keys,
            layer.fingerprint.as_deref().unwrap_or("-"),
            layer.strict,
            layer.applied,
        ));
        for diagnostic in &layer.diagnostics {
            let key_path = if diagnostic.key_path.is_empty() {
                "(root)"
            } else {
                &diagnostic.key_path
            };
            block.push_str(&format!(
                "    diagnostic: {} at {} (line {}, column {}): {}\n",
                diagnostic.code, key_path, diagnostic.line, diagnostic.column, diagnostic.message,
            ));
        }
    }
    block.push_str("Config fingerprint: ");
    block.push_str(view.fingerprint());
    block
}

/// 渲染人类可读报告。末尾不带换行；调用方用 `write_line_stdout` 写出。
pub fn render_report(checks: &[Check], layers: &ConfigLayerView) -> String {
    let mut report = String::from("Kiana doctor (read-only)\n\n");
    for check in checks {
        report.push_str(check.status.prefix());
        report.push_str(check.name);
        report.push_str(": ");
        report.push_str(&check.detail);
        report.push('\n');
        if let Some(hint) = &check.hint {
            report.push_str("       hint: ");
            report.push_str(hint);
            report.push('\n');
        }
    }
    let block = render_config_layers(layers);
    if !block.is_empty() {
        report.push('\n');
        report.push_str(&block);
        report.push('\n');
    }
    let summary = summarize(checks);
    report.push_str(&format!(
        "\nSummary: {} OK, {} WARN, {} FAIL",
        summary.ok, summary.warn, summary.fail
    ));
    report
}

/// 渲染单行 JSON 报告，末尾不带换行。
pub fn render_json_report(checks: &[Check], layers: &ConfigLayerView) -> String {
    render_json_report_with_config(checks, layers, &[])
}

fn render_json_report_with_config(
    checks: &[Check],
    layers: &ConfigLayerView,
    config_checks: &[Check],
) -> String {
    let config_status = |check: &Check| {
        if config_checks.is_empty() || check.hint.is_none() {
            json!({ "status": check.status.json_label(), "detail": check.detail })
        } else {
            json!({ "status": check.status.json_label(), "detail": check.detail, "hint": check.hint })
        }
    };
    let audit = config_checks
        .iter()
        .chain(checks)
        .find(|check| check.name == CONFIG_AUDIT_CHECK)
        .map_or_else(
            || json!({ "status": "warn", "detail": "config audit check was not collected" }),
            config_status,
        );
    let watch = config_checks
        .iter()
        .chain(checks)
        .find(|check| check.name == CONFIG_WATCH_CHECK)
        .map_or_else(
            || json!({ "status": "warn", "detail": "config watch check was not collected" }),
            config_status,
        );
    let rows: Vec<_> = checks
        .iter()
        .map(|check| {
            json!({
                "name": check.name,
                "status": check.status.json_label(),
                "detail": check.detail,
                "hint": check.hint,
            })
        })
        .collect();
    let mut config = layers.to_json_value();
    if let Some(config) = config.as_object_mut() {
        config.insert("watch".to_owned(), watch);
        config.insert("audit".to_owned(), audit);
    }
    let mut report = json!({
        "ok": !summary_has_failure(checks),
        "checks": rows,
        "config": config,
    });
    let mut homes = vec![expand_tilde_path("~")];
    homes.extend(
        ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(non_empty_env),
    );
    homes.sort_unstable_by_key(|home| std::cmp::Reverse(home.len()));
    for home in homes {
        let path = Path::new(&home);
        if path.is_absolute() && path.parent().is_some() {
            redact_home(&mut report, home.trim_end_matches(['/', '\\']));
        }
    }
    kiana_json::js_object::stringify(&report)
}

fn redact_home(value: &mut Value, home: &str) {
    match value {
        Value::String(text) => *text = redact_home_in_text(text, home),
        Value::Array(values) => values.iter_mut().for_each(|value| redact_home(value, home)),
        Value::Object(entries) => entries
            .values_mut()
            .for_each(|value| redact_home(value, home)),
        _ => {}
    }
}

fn is_path_segment_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.')
}

fn redact_home_in_text(text: &str, home: &str) -> String {
    if home.is_empty() || !text.contains(home) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find(home) {
        let start = cursor + rel;
        let end = start + home.len();
        let before_ok = text[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !is_path_segment_char(ch) && ch != '/' && ch != '\\');
        let after_ok = text[end..]
            .chars()
            .next()
            .is_none_or(|ch| ch == '/' || ch == '\\' || !is_path_segment_char(ch));
        if before_ok && after_ok {
            out.push_str(&text[cursor..start]);
            out.push('~');
            cursor = end;
        } else {
            let next_char_len = text[start..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[cursor..start + next_char_len]);
            cursor = start + next_char_len;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

// ---------------------------------------------------------------------------
// 版本与终端
// ---------------------------------------------------------------------------

/// 版本与平台：`<CARGO_PKG_VERSION> (<os> <arch>)`。
///
/// 版本号按任务约束用 `env!("CARGO_PKG_VERSION")`，不读取 CLI 的 release 版本常量
/// （`--version` 的展示口径由另一处维护）。
pub fn version_check() -> Check {
    Check::ok(
        "version",
        format!(
            "{} ({} {})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    )
}

/// 终端能力探测结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalInfo {
    /// `TERM`（空白视为未设置）。
    pub term: Option<String>,
    /// `COLORTERM`（空白视为未设置）。
    pub colorterm: Option<String>,
    /// stdin 是否是终端。
    pub stdin_is_tty: bool,
    /// stdout 是否是终端。
    pub stdout_is_tty: bool,
}

impl TerminalInfo {
    /// 从环境变量与标准流探测。
    pub fn detect() -> Self {
        Self {
            term: non_empty_env("TERM"),
            colorterm: non_empty_env("COLORTERM"),
            stdin_is_tty: std::io::stdin().is_terminal(),
            stdout_is_tty: std::io::stdout().is_terminal(),
        }
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// 只有“输出是 TTY 且 `TERM` 缺失或为 `dumb`”才告警：管道/重定向下没有颜色是正常的。
pub fn evaluate_terminal(info: &TerminalInfo) -> Check {
    let term = info.term.as_deref().unwrap_or("(unset)");
    let colorterm = info.colorterm.as_deref().unwrap_or("(unset)");
    let detail = format!(
        "TERM={term}, COLORTERM={colorterm}, stdin={}, stdout={}",
        tty_label(info.stdin_is_tty),
        tty_label(info.stdout_is_tty)
    );
    let limited = info
        .term
        .as_deref()
        .is_none_or(|term| term.eq_ignore_ascii_case("dumb"));
    if limited && info.stdout_is_tty {
        Check::warn(
            "terminal",
            detail,
            "TERM is unset or \"dumb\" on a TTY; colors and key handling may be limited \
             (try TERM=xterm-256color)",
        )
    } else {
        Check::ok("terminal", detail)
    }
}

fn tty_label(is_tty: bool) -> &'static str {
    if is_tty { "tty" } else { "not a tty" }
}

// ---------------------------------------------------------------------------
// 配置文件
// ---------------------------------------------------------------------------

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
fn sanitize_error_text(text: &str) -> String {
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
        None => format!("JSON syntax error: {kind}"),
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
    probe_settings_and_layers(agent_dir, cwd).0
}

fn probe_settings_and_layers(agent_dir: &Path, cwd: &Path) -> (SettingsProbe, ConfigLayers) {
    let global_read = read_text_file(&agent_dir.join("settings.json"));
    let project_read = read_text_file(&cwd.join(".kiana").join("settings.json"));
    let trust_store = ProjectTrustStore::new(&agent_dir.to_string_lossy());
    // The trust store takes a file lock. Skip it when there is no file to consult.
    let project_trusted = Path::new(trust_store.trust_path()).is_file()
        && matches!(trust_store.get(&cwd.to_string_lossy()), Ok(Some(true)));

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

async fn probe_models(path: &Path) -> ModelsState {
    if !path.exists() {
        return ModelsState::Missing;
    }
    let config = ModelConfig::load(Some(&path.to_string_lossy())).await;
    match config.get_error() {
        Some(error) => ModelsState::Invalid(sanitize_error_text(error)),
        None => ModelsState::Loaded(config.get_provider_ids().len()),
    }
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
        AuthState::Missing | AuthState::Empty | AuthState::Configured(0) => Check::warn(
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

fn probe_auth(path: &Path) -> AuthState {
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

/// 可写性。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writability {
    /// `access(W_OK)` 成功。
    Writable,
    /// `access(W_OK)` 失败，或目标不是目录。
    NotWritable,
    /// 无法判断（非 Unix 平台或路径无法表示）。
    Unknown,
}

/// 目录/文件路径的探测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathInfo {
    /// 探测的路径。
    pub path: PathBuf,
    /// 路径当前是否存在。
    pub exists: bool,
    /// 存在时是否是目录。
    pub is_dir: bool,
    /// 可写性；路径不存在时表示最近存在祖先目录的可写性。
    pub writable: Writability,
}

impl PathInfo {
    /// 探测路径；不创建任何文件。
    pub fn probe(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(metadata) => {
                let is_dir = metadata.is_dir();
                Self {
                    path: path.to_path_buf(),
                    exists: true,
                    is_dir,
                    writable: if is_dir {
                        writability(path)
                    } else {
                        Writability::NotWritable
                    },
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self {
                path: path.to_path_buf(),
                exists: false,
                is_dir: false,
                writable: match nearest_existing_ancestor(path) {
                    Some(ancestor) if ancestor.is_dir() => writability(&ancestor),
                    Some(_) => Writability::NotWritable,
                    None => Writability::Unknown,
                },
            },
            Err(_) => Self {
                path: path.to_path_buf(),
                exists: false,
                is_dir: false,
                writable: Writability::Unknown,
            },
        }
    }
}

/// 会话目录检查：不可写是 `FAIL`，因为会话保存会直接失败。
pub fn evaluate_session_dir(info: &PathInfo) -> Check {
    let path = info.path.display();
    if info.exists && !info.is_dir {
        return Check::fail(
            "session_dir",
            format!("{path} (exists but is not a directory)"),
            "move the file aside or choose another session directory",
        );
    }
    match (info.exists, info.writable) {
        (true, Writability::Writable) => Check::ok("session_dir", format!("{path} (writable)")),
        (true, Writability::NotWritable) => Check::fail(
            "session_dir",
            format!("{path} (not writable)"),
            "fix permissions or set KIANA_CODING_AGENT_SESSION_DIR / sessionDir",
        ),
        (true, Writability::Unknown) => Check::warn(
            "session_dir",
            format!("{path} (writability unknown)"),
            "verify permissions manually; session saving may fail",
        ),
        (false, Writability::Writable) => Check::ok(
            "session_dir",
            format!("{path} (not created yet; parent directory is writable)"),
        ),
        (false, Writability::NotWritable) => Check::fail(
            "session_dir",
            format!("{path} (missing and parent directory is not writable)"),
            "fix parent permissions or set KIANA_CODING_AGENT_SESSION_DIR / sessionDir",
        ),
        (false, Writability::Unknown) => Check::warn(
            "session_dir",
            format!("{path} (missing; parent writability unknown)"),
            "verify permissions manually; session saving may fail",
        ),
    }
}

/// 日志目录检查：日志失败不阻断启动，因此问题只报 `WARN`。
pub fn evaluate_logging(info: &PathInfo, level: logging::LogLevel, invalid_env: bool) -> Check {
    if level == logging::LogLevel::Off {
        return Check::ok(
            "logging",
            format!(
                "{} (disabled via {}=off; no file will be written)",
                info.path.display(),
                logging::LOG_LEVEL_ENV
            ),
        );
    }
    let rotation = format!(
        "{} cap, {} files",
        format_bytes(logging::DEFAULT_MAX_LOG_BYTES),
        logging::DEFAULT_MAX_LOG_FILES
    );
    if invalid_env {
        return Check::warn(
            "logging",
            format!(
                "{} (unrecognized {} value; falling back to {})",
                info.path.display(),
                logging::LOG_LEVEL_ENV,
                level.as_str()
            ),
            format!(
                "set {}=off|error|warn|info|debug|trace",
                logging::LOG_LEVEL_ENV
            ),
        );
    }
    let path = info.path.display();
    if info.exists && !info.is_dir {
        return Check::warn(
            "logging",
            format!("{path} (exists but is not a directory)"),
            "remove or rename that file so the log directory can be created",
        );
    }
    let detail = match (info.exists, info.writable) {
        (true, Writability::Writable) => {
            format!(
                "{path} (writable; level={}; rotation {rotation})",
                level.as_str()
            )
        }
        (true, Writability::NotWritable) => {
            format!("{path} (not writable; level={})", level.as_str())
        }
        (true, Writability::Unknown) => {
            format!("{path} (writability unknown; level={})", level.as_str())
        }
        (false, Writability::Writable) => format!(
            "{path} (created on first run; level={}; rotation {rotation})",
            level.as_str()
        ),
        (false, Writability::NotWritable) => format!(
            "{path} (cannot be created: parent directory is not writable; level={})",
            level.as_str()
        ),
        (false, Writability::Unknown) => format!(
            "{path} (missing; parent writability unknown; level={})",
            level.as_str()
        ),
    };
    // 目录不存在本身是正常状态（首次运行会创建）；只有路径不可写才需要用户处理。
    match info.writable {
        Writability::Writable => Check::ok("logging", detail),
        _ => Check::warn(
            "logging",
            detail,
            "fix the logs directory permissions; startup continues without file logging",
        ),
    }
}

/// 磁盘余量检查。无法取得时 `WARN`，低于 [`MIN_FREE_DISK_BYTES`] 时 `WARN`。
pub fn evaluate_disk(free_bytes: Option<u64>) -> Check {
    match free_bytes {
        None => Check::warn(
            "disk",
            "could not determine free space for the session directory",
            "check that the session directory or one of its parents is accessible",
        ),
        Some(bytes) if bytes < MIN_FREE_DISK_BYTES => Check::warn(
            "disk",
            format!(
                "{} free (below the {} warning threshold)",
                format_bytes(bytes),
                format_bytes(MIN_FREE_DISK_BYTES)
            ),
            "free up disk space; sessions are append-only and logs rotate on disk",
        ),
        Some(bytes) => Check::ok("disk", format!("{} free", format_bytes(bytes))),
    }
}

/// 把字节数格式化成人类可读形式（1024 进制，一位小数）。
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

// ---------------------------------------------------------------------------
// crashes.json
// ---------------------------------------------------------------------------

/// crashes.json 的探测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CrashState {
    /// 文件不存在。
    Missing,
    /// 合法数组，值为记录条数。
    Records(usize),
    /// 存在但内容不是合法记录数组。
    Unreadable,
}

/// 崩溃记录检查：只报告条数，不读取内容。
pub fn evaluate_crashes(path: &Path, state: &CrashState) -> Check {
    match state {
        CrashState::Missing | CrashState::Records(0) => {
            Check::ok("crashes", format!("{} (no crash records)", path.display()))
        }
        CrashState::Records(count) => Check::warn(
            "crashes",
            format!(
                "{} ({} recent crash record{})",
                path.display(),
                count,
                if *count == 1 { "" } else { "s" }
            ),
            "review crashes.json for the root cause, then remove it after fixing",
        ),
        CrashState::Unreadable => Check::warn(
            "crashes",
            format!("{} (exists but is not a valid crash log)", path.display()),
            "inspect or remove crashes.json; it is rewritten on the next crash",
        ),
    }
}

fn probe_crashes(path: &Path) -> CrashState {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return CrashState::Missing,
        Err(_) => return CrashState::Unreadable,
    };
    let text = String::from_utf8_lossy(&bytes);
    // 与 `read_crash_log` 一致：不剥 BOM，顶层必须是数组。
    match kiana_json::parse(&text) {
        Ok(Value::Array(records)) => CrashState::Records(records.len()),
        Ok(_) | Err(_) => CrashState::Unreadable,
    }
}

// ---------------------------------------------------------------------------
// 沙箱
// ---------------------------------------------------------------------------

/// Session sandbox status together with its doctor check and mapped diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxCheck {
    pub status: SandboxStatus,
    pub check: Check,
    pub diagnostics: Vec<(CheckStatus, String)>,
}

/// Report the effective session resolution and the severity of each diagnostic.
pub fn evaluate_sandbox<'a>(
    layers: &ConfigLayers,
    permission: PermissionMode,
    inputs: impl Into<SandboxResolveSource<'a>>,
) -> SandboxCheck {
    let resolution = resolve_sandbox(layers, permission, inputs);
    let origin = [
        "sandbox.mode",
        "sandbox.backend",
        "sandbox.bwrapPath",
        "sandbox",
    ]
    .into_iter()
    .find_map(|key| resolution.origins.get(key))
    .or_else(|| resolution.origins.values().max())
    .copied()
    .unwrap_or(ConfigLayerSource::Builtin);
    let legacy_disabled =
        origin == ConfigLayerSource::EnvDefault && resolution.status.mode == "danger-full-access";
    let explicitly_disabled = resolution.manager.explicitly_disabled() || legacy_disabled;
    let diagnostics = resolution
        .diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let status = match diagnostic.kind {
                DiagnosticKind::Error => CheckStatus::Fail,
                DiagnosticKind::Warning => CheckStatus::Warn,
                DiagnosticKind::Info => return None,
            };
            Some((status, diagnostic.message.clone()))
        })
        .collect::<Vec<_>>();
    let status = resolution.status;
    let mut detail = format!(
        "mode={} backend={} platform={} origin={} available={}",
        status.mode,
        status.backend,
        status.platform,
        origin.as_str(),
        status.available,
    );
    if let Some(reason) = &status.reason {
        detail.push_str(&format!("; {}", one_line(reason)));
    } else if explicitly_disabled {
        detail.push_str("; sandbox explicitly disabled");
    }
    for (severity, message) in &diagnostics {
        detail.push_str(&format!("; [{}] {}", severity.label(), one_line(message)));
    }

    let config_hint = "set sandbox.mode or use --sandbox to select a sandbox policy";
    let unavailable_hint = match status.platform {
        "windows" | "other" => "run Kiana in WSL2 or explicitly select --no-sandbox",
        "macos" => "check /usr/bin/sandbox-exec and sandbox.backend",
        _ => "check sandbox.backend and install bubblewrap or enable a compatible Landlock ABI",
    };
    let unconfigured = !resolution.explicit_config && diagnostics.is_empty();
    let needs_backend = !status.available
        && (!unconfigured
            || permission == PermissionMode::ReadOnly
            || matches!(status.platform, "windows" | "other"));
    let check = if diagnostics
        .iter()
        .any(|(status, _)| *status == CheckStatus::Fail)
    {
        Check::fail("sandbox", detail, config_hint)
    } else if needs_backend {
        Check::fail("sandbox", detail, unavailable_hint)
    } else if explicitly_disabled {
        Check::ok("sandbox", detail)
    } else if unconfigured {
        detail.push_str("; no explicit sandbox configuration");
        Check::warn("sandbox", detail, config_hint)
    } else if diagnostics
        .iter()
        .any(|(status, _)| *status == CheckStatus::Warn)
    {
        Check::warn("sandbox", detail, config_hint)
    } else {
        Check::ok("sandbox", detail)
    };
    SandboxCheck {
        status,
        check,
        diagnostics,
    }
}

fn probe_sandbox(layers: &ConfigLayers, cwd: &Path) -> SandboxCheck {
    let config = layers.resolve().ok();
    let permission_settings = config
        .as_ref()
        .and_then(|config| config.value().get("permissions"));
    let policy = PermissionEngine::from_settings_and_flags(
        cwd,
        permission_settings,
        &PermissionFlags::default(),
    )
    .map(|engine| engine.policy());
    let permission = policy.as_ref().map_or_else(
        || {
            if PermissionEngine::configuration_disables(cwd, permission_settings) {
                PermissionMode::Default
            } else {
                PermissionMode::Workspace
            }
        },
        |policy| policy.mode,
    );
    let inputs = SandboxResolveInputs {
        cwd: cwd.to_path_buf(),
        workspace_roots: policy
            .map_or_else(|| vec![cwd.to_path_buf()], |policy| policy.workspace_roots),
        additional_roots: Vec::new(),
        session_override: SandboxSessionOverride::default(),
        env: SandboxEnvSnapshot::from_env(),
        platform: SandboxPlatform::current(),
        probe: SandboxProbe::default(),
    };
    evaluate_sandbox(layers, permission, SandboxResolveSource::Host(&inputs))
}

// ---------------------------------------------------------------------------
// 文件系统探测辅助
// ---------------------------------------------------------------------------

fn nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut current = path.parent()?;
    loop {
        if std::fs::metadata(current).is_ok() {
            return Some(current.to_path_buf());
        }
        current = current.parent()?;
    }
}

#[cfg(unix)]
fn writability(path: &Path) -> Writability {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return Writability::Unknown;
    };
    // SAFETY: 只读查询；`c_path` 以 NUL 结尾且在本调用期间有效。
    if unsafe { libc::access(c_path.as_ptr(), libc::W_OK) } == 0 {
        Writability::Writable
    } else {
        Writability::NotWritable
    }
}

#[cfg(not(unix))]
fn writability(_path: &Path) -> Writability {
    Writability::Unknown
}

#[cfg(unix)]
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let target = if path.exists() {
        path.to_path_buf()
    } else {
        nearest_existing_ancestor(path)?
    };
    let c_path = CString::new(target.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `stats` 是合法的可写指针；成功时内核初始化它。
    if unsafe { libc::statvfs(c_path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: 返回 0 表示 `stats` 已被内核完整初始化。
    let stats = unsafe { stats.assume_init() };
    let block_size = if stats.f_frsize > 0 {
        stats.f_frsize
    } else {
        stats.f_bsize
    } as u64;
    Some((stats.f_bavail as u64).saturating_mul(block_size))
}

#[cfg(not(unix))]
fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

// ---------------------------------------------------------------------------
// 汇总
// ---------------------------------------------------------------------------

/// 按固定顺序收集所有检查。`agent_dir` 与 `cwd` 由调用方解析后传入，便于测试。
pub async fn collect_checks(agent_dir: &Path, cwd: &Path) -> Vec<Check> {
    collect_checks_with_offline(agent_dir, cwd, false).await
}

async fn collect_checks_with_offline(agent_dir: &Path, cwd: &Path, offline: bool) -> Vec<Check> {
    let mut checks = Vec::new();
    checks.push(version_check());
    checks.push(evaluate_terminal(&TerminalInfo::detect()));

    let (settings, config_layers) = probe_settings_and_layers(agent_dir, cwd);
    checks.push(evaluate_config_file(
        "settings.global",
        &agent_dir.join("settings.json"),
        &settings.global,
    ));
    checks.push(evaluate_config_file(
        "settings.project",
        &cwd.join(".kiana").join("settings.json"),
        &settings.project,
    ));

    let models_path = agent_dir.join("models.json");
    let models_state = probe_models(&models_path).await;
    checks.push(evaluate_models(&models_path, &models_state));

    let auth_path = agent_dir.join("auth.json");
    let auth_state = probe_auth(&auth_path);
    checks.push(evaluate_auth(&auth_path, &auth_state));

    let session_dir = resolve_session_dir(
        non_empty_env(ENV_SESSION_DIR).as_deref(),
        settings.session_dir.as_deref(),
        &kiana_core::config::get_sessions_dir(),
        cwd,
    );
    let session_info = PathInfo::probe(&session_dir);
    checks.push(evaluate_session_dir(&session_info));
    checks.push(evaluate_disk(free_bytes(&session_dir)));

    checks.push(probe_sandbox(&config_layers, cwd).check);

    let crashes_path = PathBuf::from(crash_log_path(Some(&agent_dir.to_string_lossy())));
    let crash_state = probe_crashes(&crashes_path);
    checks.push(evaluate_crashes(&crashes_path, &crash_state));

    let raw_level = std::env::var(logging::LOG_LEVEL_ENV).ok();
    let level = logging::level_from_env_value(raw_level.as_deref());
    let invalid_level = raw_level
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty() && logging::parse_level(value).is_none());
    let log_dir = logging::log_dir(agent_dir);
    let log_info = PathInfo::probe(&log_dir);
    checks.push(evaluate_logging(&log_info, level, invalid_level));

    let snapshot = crate::ops_status::OpsStatusSnapshot::collect(
        agent_dir,
        &session_dir,
        &config_layers,
        offline,
        None,
    );
    checks.push(classify(
        &probe_updates_with_offline(agent_dir, &config_layers, offline).await,
    ));
    checks.push(classify_telemetry(&snapshot));
    checks.push(probe_work_protocol_fixture());
    checks
}

fn probe_work_protocol_fixture() -> Check {
    const NAME: &str = "work_protocol_fixture";
    match validate_work_protocol_fixture() {
        Ok(detail) => Check::ok(NAME, detail),
        Err(detail) => Check::fail(
            NAME,
            detail,
            "verify the installation's protocol/manifest.json and golden fixtures",
        ),
    }
}

fn validate_work_protocol_fixture() -> Result<&'static str, &'static str> {
    use std::collections::BTreeSet;

    use kiana_session_core::work_protocol::{MANIFEST_JSON, commands::WorkCommand, manifest};

    serde_json::from_str::<Value>(MANIFEST_JSON)
        .map_err(|_| "invalid embedded protocol manifest")?;
    let embedded = manifest();
    let partitions = embedded["read_partitions"]
        .as_object()
        .ok_or("missing protocol read partitions")?;
    let mut read_methods = BTreeSet::new();
    for (partition, methods) in partitions {
        for method in methods
            .as_array()
            .ok_or("invalid protocol read partition")?
        {
            let name = method.as_str().ok_or("invalid protocol read method")?;
            let spec = &embedded["methods"][name];
            if !read_methods.insert(name)
                || spec["partition"].as_str() != Some(partition.as_str())
                || spec["access"] != "read"
                || spec["since"] != 3
            {
                return Err("invalid protocol read method registration");
            }
        }
    }
    let commands = embedded["enums"]["WorkCommand"]
        .as_array()
        .ok_or("missing work.command names")?;
    if embedded["schema_version"] != 3
        || embedded["read_partition_count"] != 17
        || embedded["read_method_count"] != 19
        || partitions.len() != 17
        || read_methods.len() != 19
        || commands.len() != 31
        || !commands.iter().map(Value::as_str).eq(WorkCommand::ALL
            .iter()
            .map(|command| Some(command.as_str())))
    {
        return Err("unexpected v3 protocol manifest shape");
    }

    let package = kiana_core::config::get_package_dir().join("protocol");
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let Some(protocol) = [package, workspace].into_iter().find(|root| root.exists()) else {
        return Ok("embedded v3 manifest validated (golden fixtures are not installed)");
    };
    let installed: Value = serde_json::from_slice(
        &std::fs::read(protocol.join("manifest.json"))
            .map_err(|_| "unreadable protocol manifest")?,
    )
    .map_err(|_| "invalid protocol manifest JSON")?;
    if &installed != embedded {
        return Err("installed protocol manifest differs from the embedded manifest");
    }

    let fixture_dir = protocol.join("fixtures");
    if !fixture_dir.exists() {
        return Ok("v3 manifest validated (golden fixtures are not installed)");
    }
    let replay = embedded["fixtures"]
        .as_object()
        .ok_or("missing replay fixtures in protocol manifest")?;
    for entry in replay.values() {
        for field in ["input", "expected"] {
            let path = entry[field].as_str().ok_or("invalid replay fixture path")?;
            if !protocol.join(path).is_file() {
                return Err("a replay fixture from the protocol manifest is missing");
            }
        }
    }
    for path in [
        "methods/methods.jsonl",
        "methods/events.jsonl",
        "ui-contract/errors.json",
        "ui-contract/recovery.json",
    ] {
        if !fixture_dir.join(path).is_file() {
            return Err("a protocol method, event, or UI fixture is missing");
        }
    }
    validate_fixture_directory(&fixture_dir, &fixture_dir.join("replay/truncated.jsonl"))?;
    Ok("v3 manifest and golden fixture JSON validated")
}

fn validate_fixture_directory(dir: &Path, truncated: &Path) -> Result<(), &'static str> {
    for entry in std::fs::read_dir(dir).map_err(|_| "unreadable protocol fixture directory")? {
        let entry = entry.map_err(|_| "unreadable protocol fixture entry")?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|_| "unreadable protocol fixture entry")?;
        if kind.is_dir() {
            validate_fixture_directory(&path, truncated)?;
            continue;
        }
        if !kind.is_file()
            && matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("json" | "jsonl")
            )
        {
            return Err("protocol JSON fixtures must be regular files");
        }
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("json") => {
                let bytes = std::fs::read(&path).map_err(|_| "unreadable protocol JSON fixture")?;
                serde_json::from_slice::<Value>(&bytes)
                    .map_err(|_| "invalid protocol JSON fixture")?;
            }
            Some("jsonl") => {
                let text = std::fs::read_to_string(&path)
                    .map_err(|_| "unreadable protocol JSONL fixture")?;
                let lines = if path == truncated {
                    // This replay case must end with an intentionally incomplete frame.
                    let (complete, tail) =
                        text.rsplit_once('\n').ok_or("missing truncated frame")?;
                    if !serde_json::from_str::<Value>(tail).is_err_and(|error| error.is_eof())
                        || tail.trim().is_empty()
                    {
                        return Err("invalid truncated replay fixture");
                    }
                    complete
                } else {
                    &text
                };
                if lines.trim().is_empty()
                    || lines
                        .lines()
                        .any(|line| serde_json::from_str::<Value>(line).is_err())
                {
                    return Err("invalid protocol JSONL fixture");
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct UpdateProbe {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub network_error: Option<String>,
    pub skipped: Option<String>,
    pub install_writable: std::io::Result<()>,
}

pub fn classify(probe: &UpdateProbe) -> Check {
    if let Err(error) = &probe.install_writable {
        return Check::fail(
            "updates",
            format!("install directory is not writable: {error}"),
            "check the install directory permissions or ask the package manager to update Kiana",
        );
    }
    let current = &probe.current_version;
    if let Some(error) = &probe.network_error {
        return Check::warn(
            "updates",
            format!(
                "current {current}; version check failed: {}",
                one_line(error)
            ),
            "check your network connection and try again",
        );
    }
    if let Some(reason) = &probe.skipped {
        return Check::ok("updates", format!("current {current}; skipped ({reason})"));
    }
    if let Some(latest) = &probe.latest_version {
        return Check::ok("updates", format!("current {current}; latest {latest}"));
    }
    Check::ok(
        "updates",
        format!("current {current}; no latest version reported"),
    )
}

pub async fn probe_updates(agent_dir: &Path, layers: &ConfigLayers) -> UpdateProbe {
    probe_updates_with_offline(agent_dir, layers, false).await
}

async fn probe_updates_with_offline(
    agent_dir: &Path,
    layers: &ConfigLayers,
    offline: bool,
) -> UpdateProbe {
    use kiana_core::changelog::{
        VersionCheckOptions, format_version_check_error, get_latest_kiana_version,
        is_version_check_configured,
    };
    use kiana_core::config::VERSION;
    use kiana_core::updates::{VersionCache, VersionCheckPolicy, should_skip_version_check};
    let install_writable = crate::install_context::process_install_root().map_or(Ok(()), |root| {
        if PathInfo::probe(&root).writable == Writability::NotWritable {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                root.display().to_string(),
            ))
        } else {
            Ok(())
        }
    });
    let mut probe = UpdateProbe {
        current_version: VERSION.to_owned(),
        latest_version: None,
        network_error: None,
        skipped: None,
        install_writable,
    };
    let offline_env = std::env::var_os("KIANA_OFFLINE");
    let skip = std::env::var("KIANA_SKIP_VERSION_CHECK").ok();
    let source_build = std::env::var("KIANA_SOURCE_BUILD").ok();
    let source_build = source_build.as_deref().is_some_and(|flag| {
        ["1", "true", "yes", "on"]
            .iter()
            .any(|truthy| flag.trim().eq_ignore_ascii_case(truthy))
    }) || std::env::current_exe().is_ok_and(|exe| {
        exe.ancestors()
            .skip(1)
            .take(2)
            .any(|dir| dir.join(".fingerprint").is_dir())
    });
    let check_enabled = layers
        .resolve()
        .ok()
        .and_then(|merged| {
            merged
                .value()
                .pointer("/updates/check")
                .and_then(Value::as_bool)
        })
        .unwrap_or(true);
    let policy = VersionCheckPolicy {
        offline,
        offline_env: offline_env.as_deref(),
        skip_env: skip.as_deref(),
        is_source_build: source_build,
        api_base_url: is_version_check_configured().then_some("configured"),
        check_enabled,
        ..VersionCheckPolicy::default()
    };
    if let Some(reason) = should_skip_version_check(&policy) {
        use kiana_core::updates::VersionCheckSkipReason::*;
        probe.skipped = Some(
            match reason {
                Offline => "offline",
                EnvDisabled => "environment",
                SourceBuild => "source build",
                Unconfigured => "unconfigured",
                ConfigDisabled => "settings",
            }
            .to_owned(),
        );
        return probe;
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if let Ok(Some(cache)) = VersionCache::load(agent_dir)
        && cache.is_fresh(now_ms)
    {
        probe.latest_version = crate::self_update::action::normalize_version(&cache.latest_version)
            .ok()
            .map(str::to_owned);
        return probe;
    }
    let options = VersionCheckOptions {
        timeout_ms: Some(3_000),
        retry: Some(false),
    };
    match get_latest_kiana_version(VERSION, &options).await {
        Ok(latest) => {
            probe.latest_version = latest
                .as_deref()
                .and_then(|version| crate::self_update::action::normalize_version(version).ok())
                .map(str::to_owned);
        }
        Err(error) => probe.network_error = Some(format_version_check_error(&error)),
    }
    probe
}

pub fn classify_telemetry(snapshot: &crate::ops_status::OpsStatusSnapshot) -> Check {
    let telemetry = &snapshot.telemetry;
    if let Some(error) = &telemetry.last_error {
        return Check::warn(
            "telemetry",
            one_line(error),
            "check the telemetry exporter configuration",
        );
    }
    if let Some(reason) = &telemetry.disabled_reason {
        return Check::warn(
            "telemetry",
            format!("disabled ({reason})"),
            "check telemetry settings if you expected exports",
        );
    }
    if telemetry.enabled {
        Check::ok("telemetry", "enabled")
    } else {
        Check::warn("telemetry", "disabled", "check the telemetry settings")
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

/// `sessionDir` 优先级：环境变量 > settings > 默认目录。相对路径按 `cwd` 解析。
///
/// 空环境变量按未设置处理（与启动流程的 JS 真值语义一致）。
pub fn resolve_session_dir(
    env_value: Option<&str>,
    settings_value: Option<&str>,
    default_dir: &Path,
    cwd: &Path,
) -> PathBuf {
    let chosen = env_value
        .filter(|value| !value.is_empty())
        .map(expand_tilde_path)
        .or_else(|| {
            settings_value
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        });
    match chosen {
        Some(value) => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            }
        }
        None => default_dir.to_path_buf(),
    }
}

fn one_line(value: &str) -> String {
    const MAX_CHARS: usize = 300;
    let sanitized = logging::single_line(value);
    if sanitized.chars().count() <= MAX_CHARS {
        sanitized
    } else {
        let truncated: String = sanitized.chars().take(MAX_CHARS - 3).collect();
        format!("{truncated}...")
    }
}

fn diagnostic_env_snapshot() -> EnvSnapshot {
    // Preserve process origin even when a variable's value is not valid UTF-8.
    EnvSnapshot::from_map(
        std::env::vars_os()
            .filter_map(|(name, value)| {
                Some((
                    name.into_string().ok()?,
                    value.to_string_lossy().into_owned(),
                ))
            })
            .collect(),
    )
}

fn render_environment(snapshot: &EnvSnapshot) -> String {
    let mut rows = BTreeMap::new();
    for spec in env_registry() {
        let process = snapshot.get(spec.name);
        if spec.class != EnvClass::Internal || process.is_some() {
            rows.insert(
                spec.name,
                environment_row(spec.name, spec.class, process, spec.default, spec.secret),
            );
        }
    }
    for (name, value) in snapshot.iter() {
        if let Some(family) = env_internal_family(name) {
            rows.entry(name).or_insert_with(|| {
                environment_row(name, family.class, Some(value), None, family.secret)
            });
        }
    }

    let mut report = String::from("NAME CLASS ORIGIN VALUE\n");
    report.extend(rows.into_values());
    report
}

fn environment_row(
    name: &str,
    class: EnvClass,
    process: Option<&str>,
    default: Option<&str>,
    secret: bool,
) -> String {
    let (origin, value) = match (process, default) {
        (Some(value), _) => ("process", Some(value)),
        (None, Some(value)) => ("default", Some(value)),
        (None, None) => ("unset", None),
    };
    let value = match value {
        None => "-".to_owned(),
        Some(_) if secret => "***".to_owned(),
        Some(value) => escape_control_characters(value),
    };
    format!(
        "{} {} {origin} {value}\n",
        escape_control_characters(name),
        class.as_str(),
    )
}

fn escape_control_characters(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_control() {
            escaped.extend(character.escape_debug());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

// ---------------------------------------------------------------------------
// 命令入口
// ---------------------------------------------------------------------------

const DOCTOR_USAGE: &str = "Usage: kiana doctor [--help] [--env] [--json] [--strict]";

/// 帮助文本。
const DOCTOR_HELP: &str = "\
kiana doctor - read-only environment diagnostics

Usage:
  kiana doctor [--help]
  kiana doctor --env
  kiana doctor --json [--strict]
  kiana doctor --strict

Checks version/platform, terminal capabilities, settings/models/auth files, the
session directory, free disk space, the sandbox backend, recent crash records,
the rolling log setup, and the configuration audit log. Secrets are never printed.

--env lists registered environment variables, their origins, and masked values.
--json prints the check results as a single JSON object.
--offline skips network checks.
--strict exits with 1 on any warning or failure.

Exit code: 0 for --env or when every check is OK or WARN, 1 when any check FAILs.";

/// 在应用解析全局参数之前识别 doctor 命令。
pub fn is_doctor_command(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("doctor")
}

/// 执行 `kiana doctor`。调用方必须先用 [`is_doctor_command`] 判断。
pub async fn run_doctor_command(args: &[String], output: &Output) -> CliResult<i32> {
    match render_headless_doctor(args.get(1..).unwrap_or_default()).await {
        Ok((report, code)) => {
            output.write_stdout(&report);
            Ok(code)
        }
        Err(error) => {
            output.write_line_stderr(&error);
            Ok(1)
        }
    }
}

/// Render doctor with arguments after the command name. Success contains the exact stdout bytes
/// and exit code (including failed health checks). Usage errors are returned for stderr.
pub async fn render_headless_doctor(rest: &[String]) -> Result<(String, i32), String> {
    let help = rest.iter().any(|arg| arg == "--help" || arg == "-h");
    let show_environment = rest.iter().any(|arg| arg == "--env");
    if (!help || show_environment)
        && let Some(unknown) = rest.iter().find(|arg| {
            !matches!(
                arg.as_str(),
                "" | "--env" | "--json" | "--offline" | "--strict" | "--help" | "-h"
            )
        })
    {
        return Err(format!(
            "Error: unknown doctor argument: {unknown}\n{DOCTOR_USAGE}"
        ));
    }
    if help {
        return Ok((format!("{DOCTOR_HELP}\n"), 0));
    }
    if show_environment {
        return Ok((render_environment(&diagnostic_env_snapshot()), 0));
    }

    let agent_dir = get_agent_dir();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let offline = rest.iter().any(|arg| arg == "--offline");
    let checks = collect_checks_with_offline(&agent_dir, &cwd, offline).await;
    let layers = collect_config_layers(&cwd);
    let config_checks = collect_config_checks(&agent_dir);
    let strict_failure = rest.iter().any(|arg| arg == "--strict")
        && checks
            .iter()
            .chain(&config_checks)
            .any(|check| check.status != CheckStatus::Ok);
    let report = if rest.iter().any(|arg| arg == "--json") {
        render_json_report_with_config(&checks, &layers, &config_checks)
    } else {
        let mut report = render_report(&checks, &layers);
        for check in config_checks {
            report.push_str(&format!(
                "\n{}{}: {}",
                check.status.prefix(),
                check.name,
                check.detail
            ));
            if let Some(hint) = check.hint {
                report.push_str(&format!("\n       hint: {hint}"));
            }
        }
        report
    };
    Ok((
        format!("{report}\n"),
        if strict_failure {
            1
        } else {
            exit_code(&checks)
        },
    ))
}

pub use render_headless_doctor as run_doctor_for_headless;

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_escapes_values_and_reports_internal_families() {
        let snapshot = EnvSnapshot::from_map(
            [
                (
                    "KIANA_OUTPUT_LANGUAGE".to_owned(),
                    "a\nb\t\u{1b}".to_owned(),
                ),
                ("KIANA_EVAL_DOCTOR".to_owned(), "".to_owned()),
            ]
            .into_iter()
            .collect(),
        );
        let report = render_environment(&snapshot);

        assert!(report.contains("KIANA_EVAL_DOCTOR Internal process ***\n"));
        assert!(report.contains("KIANA_OUTPUT_LANGUAGE A process a\\nb\\t\\u{1b}\n"));
        assert!(!report.contains("KIANA_SESSION_ID "));
    }

    fn path_info(path: &str, exists: bool, is_dir: bool, writable: Writability) -> PathInfo {
        PathInfo {
            path: PathBuf::from(path),
            exists,
            is_dir,
            writable,
        }
    }

    #[test]
    fn status_labels_and_prefixes_are_stable() {
        assert_eq!(CheckStatus::Ok.label(), "OK");
        assert_eq!(CheckStatus::Warn.label(), "WARN");
        assert_eq!(CheckStatus::Fail.label(), "FAIL");
        assert_eq!(CheckStatus::Ok.prefix().len(), 7);
        assert_eq!(CheckStatus::Warn.prefix().len(), 7);
        assert_eq!(CheckStatus::Fail.prefix().len(), 7);
    }

    #[test]
    fn version_check_uses_the_package_version() {
        let check = version_check();
        assert_eq!(check.name, "version");
        assert_eq!(check.status, CheckStatus::Ok);
        assert!(check.detail.contains(env!("CARGO_PKG_VERSION")));
        assert!(check.detail.contains(std::env::consts::OS));
        assert!(check.detail.contains(std::env::consts::ARCH));
    }

    #[test]
    fn terminal_warns_only_on_a_tty_with_limited_term() {
        let base = TerminalInfo {
            term: Some("xterm-256color".to_string()),
            colorterm: Some("truecolor".to_string()),
            stdin_is_tty: true,
            stdout_is_tty: true,
        };
        assert_eq!(evaluate_terminal(&base).status, CheckStatus::Ok);

        let missing = TerminalInfo {
            term: None,
            ..base.clone()
        };
        assert_eq!(evaluate_terminal(&missing).status, CheckStatus::Warn);

        let dumb = TerminalInfo {
            term: Some("dumb".to_string()),
            ..base.clone()
        };
        assert_eq!(evaluate_terminal(&dumb).status, CheckStatus::Warn);

        let redirected = TerminalInfo {
            stdout_is_tty: false,
            ..dumb
        };
        assert_eq!(evaluate_terminal(&redirected).status, CheckStatus::Ok);
    }

    #[test]
    fn config_file_states_map_to_expected_statuses() {
        let path = Path::new("/tmp/settings.json");
        assert_eq!(
            evaluate_config_file("settings.global", path, &ConfigFileState::Missing).status,
            CheckStatus::Ok
        );
        assert_eq!(
            evaluate_config_file("settings.global", path, &ConfigFileState::Parsed).status,
            CheckStatus::Ok
        );
        for state in [
            ConfigFileState::Invalid("unexpected token".to_string()),
            ConfigFileState::Unreadable("permission denied".to_string()),
        ] {
            let check = evaluate_config_file("settings.global", path, &state);
            assert_eq!(check.status, CheckStatus::Fail);
            assert!(check.hint.is_some());
        }
    }

    #[test]
    fn models_states_report_provider_counts() {
        let path = Path::new("/tmp/models.json");
        assert_eq!(
            evaluate_models(path, &ModelsState::Missing).status,
            CheckStatus::Ok
        );
        assert_eq!(
            evaluate_models(path, &ModelsState::Loaded(0)).status,
            CheckStatus::Ok
        );
        let configured = evaluate_models(path, &ModelsState::Loaded(2));
        assert_eq!(configured.status, CheckStatus::Ok);
        assert!(configured.detail.contains('2'));

        let invalid = evaluate_models(
            path,
            &ModelsState::Invalid("parse error\nFile: /tmp/models.json".to_string()),
        );
        assert_eq!(invalid.status, CheckStatus::Fail);
        assert!(!invalid.detail.contains('\n'));
        assert!(invalid.hint.is_some());
    }

    #[test]
    fn json_syntax_errors_drop_the_excerpt_but_keep_the_position() {
        let raw = r#"Unexpected token 'x', "{"apiKey": "sk-secret"}" is not valid JSON in JSON at position 13 (line 1 column 14)"#;
        assert_eq!(
            sanitize_error_text(raw),
            "JSON syntax error: invalid JSON text at 13 (line 1 column 14)"
        );
        assert_eq!(
            sanitize_error_text("Unexpected end of JSON input"),
            "JSON syntax error: unexpected end of input"
        );

        // 判定函数也负责兜底：即使调用方塞进来原始文案，也不会出现在报告里。
        let check = evaluate_config_file(
            "settings.global",
            Path::new("/tmp/settings.json"),
            &ConfigFileState::Invalid(raw.to_string()),
        );
        assert!(!check.detail.contains("sk-secret"));
        assert!(!check.detail.contains("apiKey"));
        assert!(
            check
                .detail
                .contains("invalid JSON text at 13 (line 1 column 14)")
        );
    }

    #[test]
    fn migration_errors_do_not_echo_the_top_level_value() {
        let raw = "Cannot use 'in' operator to search for 'queueMode' in sk-secret";
        assert_eq!(
            sanitize_error_text(raw),
            "settings root is not a JSON object"
        );
        assert!(!sanitize_error_text(raw).contains("sk-secret"));
    }

    #[test]
    fn serde_string_values_are_redacted_from_error_text() {
        let raw = r#"  - root: invalid type: string "sk-secret", expected u64"#;
        let sanitized = sanitize_error_text(raw);
        assert_eq!(
            sanitized,
            "  - root: invalid type: string \"…\", expected u64"
        );
        assert!(!sanitized.contains("sk-secret"));

        // schema 错误的字段路径与期望值是安全的，原样保留。
        let schema = "  - providers.openai.apiKey: must be string";
        assert_eq!(sanitize_error_text(schema), schema);
    }

    #[test]
    fn auth_reports_configuration_without_any_values() {
        let path = Path::new("/tmp/auth.json");
        let configured = evaluate_auth(path, &AuthState::Configured(2));
        assert_eq!(configured.status, CheckStatus::Ok);
        assert!(configured.detail.contains('2'));
        assert!(!configured.detail.contains("sk-"));

        for state in [
            AuthState::Missing,
            AuthState::Empty,
            AuthState::Configured(0),
        ] {
            let check = evaluate_auth(path, &state);
            assert_eq!(check.status, CheckStatus::Warn);
            assert!(check.hint.is_some());
        }

        let invalid = evaluate_auth(path, &AuthState::Invalid);
        assert_eq!(invalid.status, CheckStatus::Fail);
        assert!(invalid.hint.is_some());
    }

    #[test]
    fn auth_probe_never_retains_secret_values() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("auth.json");

        assert_eq!(probe_auth(&path), AuthState::Missing);

        std::fs::write(&path, "{}").expect("write auth");
        assert_eq!(probe_auth(&path), AuthState::Configured(0));

        std::fs::write(
            &path,
            r#"{"anthropic":{"type":"api_key","key":"sk-doctor-secret"}}"#,
        )
        .expect("write auth");
        let state = probe_auth(&path);
        assert_eq!(state, AuthState::Configured(1));
        assert!(!format!("{state:?}").contains("sk-doctor-secret"));

        std::fs::write(&path, "   \n").expect("write auth");
        assert_eq!(probe_auth(&path), AuthState::Empty);

        std::fs::write(&path, "{not json").expect("write auth");
        assert_eq!(probe_auth(&path), AuthState::Invalid);

        std::fs::write(&path, "[]").expect("write auth");
        assert_eq!(probe_auth(&path), AuthState::Invalid);
    }

    #[test]
    fn session_dir_check_rejects_files_and_unwritable_parents() {
        let file = path_info("/tmp/sessions", true, false, Writability::NotWritable);
        assert_eq!(evaluate_session_dir(&file).status, CheckStatus::Fail);

        let writable = path_info("/tmp/sessions", true, true, Writability::Writable);
        assert_eq!(evaluate_session_dir(&writable).status, CheckStatus::Ok);

        let not_writable = path_info("/tmp/sessions", true, true, Writability::NotWritable);
        assert_eq!(
            evaluate_session_dir(&not_writable).status,
            CheckStatus::Fail
        );

        let missing_ok = path_info("/tmp/missing/sessions", false, false, Writability::Writable);
        assert_eq!(evaluate_session_dir(&missing_ok).status, CheckStatus::Ok);

        let missing_bad = path_info(
            "/tmp/missing/sessions",
            false,
            false,
            Writability::NotWritable,
        );
        assert_eq!(evaluate_session_dir(&missing_bad).status, CheckStatus::Fail);

        let unknown = path_info("/tmp/sessions", false, false, Writability::Unknown);
        assert_eq!(evaluate_session_dir(&unknown).status, CheckStatus::Warn);
    }

    #[test]
    fn logging_check_honors_off_and_invalid_env_values() {
        let info = path_info("/tmp/logs", true, true, Writability::Writable);
        let check = evaluate_logging(&info, logging::LogLevel::Info, false);
        assert_eq!(check.status, CheckStatus::Ok);
        assert!(check.detail.contains("level=info"));
        assert!(check.detail.contains("8.0 MiB"));

        let off = evaluate_logging(&info, logging::LogLevel::Off, false);
        assert_eq!(off.status, CheckStatus::Ok);
        assert!(off.detail.contains("disabled"));

        let invalid = evaluate_logging(&info, logging::LogLevel::Info, true);
        assert_eq!(invalid.status, CheckStatus::Warn);
        assert!(invalid.hint.is_some());

        let unwritable = evaluate_logging(
            &path_info("/tmp/logs", true, true, Writability::NotWritable),
            logging::LogLevel::Info,
            false,
        );
        assert_eq!(unwritable.status, CheckStatus::Warn);

        // 全新安装时日志目录尚不存在是可用的正常状态，不应告警。
        let missing = evaluate_logging(
            &path_info("/tmp/logs", false, false, Writability::Writable),
            logging::LogLevel::Info,
            false,
        );
        assert_eq!(missing.status, CheckStatus::Ok);
        assert!(missing.detail.contains("created on first run"));

        let not_a_dir = evaluate_logging(
            &path_info("/tmp/logs", true, false, Writability::Writable),
            logging::LogLevel::Info,
            false,
        );
        assert_eq!(not_a_dir.status, CheckStatus::Warn);
        assert!(not_a_dir.hint.is_some());
    }

    #[test]
    fn disk_check_uses_the_one_gib_threshold() {
        assert_eq!(evaluate_disk(None).status, CheckStatus::Warn);
        assert_eq!(
            evaluate_disk(Some(MIN_FREE_DISK_BYTES - 1)).status,
            CheckStatus::Warn
        );
        assert_eq!(
            evaluate_disk(Some(MIN_FREE_DISK_BYTES)).status,
            CheckStatus::Ok
        );
    }

    #[test]
    fn crash_check_reports_only_counts() {
        let path = Path::new("/tmp/crashes.json");
        assert_eq!(
            evaluate_crashes(path, &CrashState::Missing).status,
            CheckStatus::Ok
        );
        assert_eq!(
            evaluate_crashes(path, &CrashState::Records(0)).status,
            CheckStatus::Ok
        );
        let warn = evaluate_crashes(path, &CrashState::Records(2));
        assert_eq!(warn.status, CheckStatus::Warn);
        assert!(warn.detail.contains('2'));
        assert_eq!(
            evaluate_crashes(path, &CrashState::Unreadable).status,
            CheckStatus::Warn
        );
    }

    #[test]
    fn crash_probe_requires_a_top_level_array() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("crashes.json");
        assert_eq!(probe_crashes(&path), CrashState::Missing);

        std::fs::write(&path, "[]").expect("write crashes");
        assert_eq!(probe_crashes(&path), CrashState::Records(0));

        std::fs::write(
            &path,
            r#"[{"timestamp":"2026-01-01T00:00:00Z","message":"boom"}]"#,
        )
        .expect("write crashes");
        assert_eq!(probe_crashes(&path), CrashState::Records(1));

        std::fs::write(&path, "{}").expect("write crashes");
        assert_eq!(probe_crashes(&path), CrashState::Unreadable);

        std::fs::write(&path, "not json").expect("write crashes");
        assert_eq!(probe_crashes(&path), CrashState::Unreadable);
    }

    #[test]
    fn evaluate_sandbox_platform_matrix() {
        use kiana_config::settings::layers::ConfigLayer;

        let cwd = tempfile::tempdir().unwrap();
        for (platform, settings, probe, severity, backend, guidance) in [
            (
                SandboxPlatform::Linux,
                json!({"mode":"workspace-write","backend":"seatbelt"}),
                SandboxProbe::default(),
                CheckStatus::Fail,
                "unavailable",
                "only available on macOS",
            ),
            (
                SandboxPlatform::Macos,
                json!({"mode":"workspace-write"}),
                SandboxProbe {
                    seatbelt: Some("/usr/bin/sandbox-exec".into()),
                    ..SandboxProbe::default()
                },
                CheckStatus::Ok,
                "macos-seatbelt",
                "origin=user",
            ),
            (
                SandboxPlatform::Windows,
                json!({"mode":"workspace-write"}),
                SandboxProbe::default(),
                CheckStatus::Fail,
                "unavailable",
                "WSL2",
            ),
            (
                SandboxPlatform::Windows,
                json!({"mode":"danger-full-access","backend":"none"}),
                SandboxProbe::default(),
                CheckStatus::Ok,
                "none",
                "explicitly disabled",
            ),
        ] {
            let layers = ConfigLayers::new().with_layer(ConfigLayer::new(
                ConfigLayerSource::User,
                json!({"sandbox":settings}),
            ));
            let inputs = SandboxResolveInputs {
                cwd: cwd.path().to_path_buf(),
                workspace_roots: Vec::new(),
                additional_roots: Vec::new(),
                session_override: SandboxSessionOverride::default(),
                env: SandboxEnvSnapshot::default(),
                platform,
                probe,
            };
            let report = evaluate_sandbox(&layers, PermissionMode::Workspace, &inputs);
            assert_eq!(report.check.status, severity, "{report:?}");
            assert!(report.check.detail.contains(&format!("backend={backend}")));
            assert!(
                report
                    .check
                    .detail
                    .contains(&format!("platform={}", platform.as_str()))
            );
            assert!(report.check.detail.contains(guidance), "{report:?}");
        }
    }

    #[test]
    fn probe_settings_respects_trust() {
        let root = tempfile::tempdir().unwrap();
        let agent_dir = root.path().join("agent");
        let cwd = root.path().join("project");
        let project = cwd.join(".kiana");
        std::fs::create_dir(&agent_dir).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("settings.json"),
            r#"{"sandbox":{"backend":"seatbelt"}}"#,
        )
        .unwrap();
        std::fs::write(
            project.join("settings.local.json"),
            r#"{"sandbox":{"mode":"read-only"}}"#,
        )
        .unwrap();

        let trust = ProjectTrustStore::new(agent_dir.to_str().unwrap());
        for decision in [None, Some(false), Some(true)] {
            if decision.is_some() {
                trust.set(cwd.to_str().unwrap(), decision).unwrap();
            }
            let (probe, layers) = probe_settings_and_layers(&agent_dir, &cwd);
            let merged = layers.resolve().unwrap();
            assert_eq!(probe.project_trusted, decision == Some(true));
            assert_eq!(
                merged.origin("sandbox.mode"),
                probe.project_trusted.then_some(ConfigLayerSource::Local)
            );
            assert_eq!(
                merged.origin("sandbox.backend"),
                probe.project_trusted.then_some(ConfigLayerSource::Project)
            );
        }
    }

    #[test]
    fn settings_probe_matches_runtime_loading_semantics() {
        let root = tempfile::tempdir().expect("tempdir");
        let agent_dir = root.path().join("agent");
        let cwd = root.path().join("project");
        std::fs::create_dir_all(&agent_dir).expect("agent dir");
        std::fs::create_dir_all(cwd.join(".kiana")).expect("project dir");

        let empty = probe_settings(&agent_dir, &cwd);
        assert_eq!(empty.global, ConfigFileState::Missing);
        assert_eq!(empty.project, ConfigFileState::Missing);
        assert_eq!(empty.session_dir, None);

        std::fs::write(
            agent_dir.join("settings.json"),
            r#"{"sessionDir":"/tmp/kiana-doctor-sessions"}"#,
        )
        .expect("write settings");
        let valid = probe_settings(&agent_dir, &cwd);
        assert_eq!(valid.global, ConfigFileState::Parsed);
        assert_eq!(
            valid.session_dir.as_deref(),
            Some("/tmp/kiana-doctor-sessions")
        );

        std::fs::write(cwd.join(".kiana").join("settings.json"), "{broken")
            .expect("write project settings");
        let broken_project = probe_settings(&agent_dir, &cwd);
        assert_eq!(broken_project.global, ConfigFileState::Parsed);
        assert!(matches!(
            broken_project.project,
            ConfigFileState::Invalid(_)
        ));

        std::fs::write(agent_dir.join("settings.json"), "{broken").expect("write settings");
        let broken_global = probe_settings(&agent_dir, &cwd);
        assert!(matches!(broken_global.global, ConfigFileState::Invalid(_)));
    }

    #[test]
    fn path_info_probes_do_not_create_directories() {
        let root = tempfile::tempdir().expect("tempdir");
        let missing = root.path().join("agent").join("logs");
        let info = PathInfo::probe(&missing);
        assert!(!info.exists);
        assert_eq!(info.writable, Writability::Writable);
        assert!(!root.path().join("agent").exists());
    }

    #[test]
    fn session_dir_precedence_matches_startup_order() {
        let default_dir = Path::new("/home/user/.kiana/agent/sessions");
        let cwd = Path::new("/work/project");

        assert_eq!(
            resolve_session_dir(
                Some("/env/sessions"),
                Some("/settings/sessions"),
                default_dir,
                cwd
            ),
            PathBuf::from("/env/sessions")
        );
        assert_eq!(
            resolve_session_dir(Some(""), Some("/settings/sessions"), default_dir, cwd),
            PathBuf::from("/settings/sessions")
        );
        assert_eq!(
            resolve_session_dir(None, Some("relative/sessions"), default_dir, cwd),
            PathBuf::from("/work/project/relative/sessions")
        );
        assert_eq!(
            resolve_session_dir(None, None, default_dir, cwd),
            default_dir
        );
    }

    #[test]
    fn format_bytes_uses_binary_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(8 * 1024 * 1024), "8.0 MiB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.0 GiB");
    }

    #[test]
    fn report_lists_every_check_with_status_and_summary() {
        let checks = vec![
            Check::ok("version", "1.0.0 (linux x86_64)"),
            Check::warn("auth", "not configured", "set an API key"),
            Check::fail("settings.global", "invalid", "fix the file"),
        ];
        let report = render_report(&checks, &ConfigLayerView::empty());
        assert!(report.starts_with("Kiana doctor (read-only)\n\n"));
        assert!(report.contains("[OK]   version: 1.0.0"));
        assert!(report.contains("[WARN] auth: not configured"));
        assert!(report.contains("       hint: set an API key"));
        assert!(report.contains("[FAIL] settings.global: invalid"));
        assert!(report.ends_with("Summary: 1 OK, 1 WARN, 1 FAIL"));
    }

    #[test]
    fn json_report_marks_missing_audit_check_as_warn() {
        let report = render_json_report(&[], &ConfigLayerView::empty());
        assert!(!report.contains('\n'));
        let report = kiana_json::parse(&report).unwrap();
        assert_eq!(
            report,
            json!({
                "ok": true,
                "checks": [],
                "config": {
                    "fingerprint": "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                    "layers": [],
                    "watch": {
                        "status": "warn",
                        "detail": "config watch check was not collected",
                    },
                    "audit": {
                        "status": "warn",
                        "detail": "config audit check was not collected",
                    },
                },
            })
        );
    }

    #[test]
    fn json_report_serializes_status_and_null_hint() {
        let checks = [
            Check::warn(CONFIG_AUDIT_CHECK, "unreadable", "check permissions"),
            Check::ok("version", "available"),
        ];
        let report = render_json_report(&checks, &ConfigLayerView::empty());
        let report = kiana_json::parse(&report).unwrap();
        assert_eq!(
            report["checks"],
            json!([
                {
                    "name": "config.audit",
                    "status": "warn",
                    "detail": "unreadable",
                    "hint": "check permissions",
                },
                {
                    "name": "version",
                    "status": "ok",
                    "detail": "available",
                    "hint": null,
                },
            ])
        );
        assert_eq!(
            report["config"]["audit"],
            json!({ "status": "warn", "detail": "unreadable" })
        );
    }

    #[test]
    fn exit_code_is_one_only_when_something_fails() {
        let ok = vec![Check::ok("a", "ok"), Check::warn("b", "warn", "hint")];
        assert_eq!(exit_code(&ok), 0);
        let failed = vec![Check::fail("c", "fail", "hint")];
        assert_eq!(exit_code(&failed), 1);
    }

    #[test]
    fn long_details_are_single_line_and_truncated() {
        let long = format!("first line\n{}", "x".repeat(400));
        let detail = one_line(&long);
        assert!(!detail.contains('\n'));
        assert!(detail.ends_with("..."));
        assert!(detail.chars().count() <= 300);
    }
}
