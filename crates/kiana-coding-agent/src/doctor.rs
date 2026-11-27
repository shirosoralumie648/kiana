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
//! - 配置文件只用 `std::fs::read` 读取，解析走与运行期相同的加载语义
//!   （`SettingsManager` + `InMemorySettingsStorage`、`ModelConfig::load`），不经过任何
//!   文件锁或写回；
//! - 会话目录与日志目录的可写性用 `access(2)` 判断，不创建探针文件；
//! - 磁盘余量用 `statvfs(2)` 读取；
//! - 沙箱探测复用 [`kiana_sandbox::SandboxManager`] 的只读探针（`bwrap` 会真的跑一次
//!   命名空间探测，最多 500ms），只用于报告实际后端。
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
//! 跑 `bwrap --version`、`statvfs`）集中在 `probe_*` 函数里。

use std::collections::BTreeMap;
use std::ffi::CString;
use std::io::{IsTerminal, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kiana_config::logging;
use kiana_config::models::config_file::ModelConfig;
use kiana_config::settings::SettingsScope;
use kiana_config::settings::audit::{self, AuditStatus};
use kiana_config::settings::env::EnvSnapshot;
use kiana_config::settings::env_registry::{EnvClass, env_internal_family, env_registry};
use kiana_config::settings::storage::{
    InMemorySettingsStorage, SettingsStorage, SettingsStorageError,
};
use kiana_config::settings::watch::{HeartbeatStatus, inspect_heartbeat};
use kiana_config::settings::{SettingsError, SettingsManager, SettingsManagerCreateOptions};
use kiana_core::config::{ENV_SESSION_DIR, expand_tilde_path, get_agent_dir};
use kiana_core::text::strip_bom;
use kiana_resources::crash_log::crash_log_path;
use kiana_sandbox::{SandboxManager, SandboxPolicy, SandboxType};
use serde_json::{Value, json};

use crate::cli::{CliResult, Output};

/// 磁盘余量的告警阈值：低于 1 GiB 时给出 `WARN`。
pub const MIN_FREE_DISK_BYTES: u64 = 1024 * 1024 * 1024;

/// `bwrap --version` 的等待上限。
const BWRAP_VERSION_TIMEOUT: Duration = Duration::from_millis(500);

const CONFIG_AUDIT_CHECK: &str = "config.audit";
const CONFIG_WATCH_CHECK: &str = "config.watch";

/// 检查结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStatus {
    /// 通过。
    Ok,
    /// 可用，但存在风险或用户尚未配置。
    Warn,
    /// 按当前配置运行会失败。
    Fail,
}

impl CheckStatus {
    /// 报告里显示的稳定词。
    pub fn label(self) -> &'static str {
        match self {
            CheckStatus::Ok => "OK",
            CheckStatus::Warn => "WARN",
            CheckStatus::Fail => "FAIL",
        }
    }

    fn json_label(self) -> &'static str {
        match self {
            CheckStatus::Ok => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
        }
    }

    /// 行首前缀，宽度固定为 7 列，保证后续列对齐。
    fn prefix(self) -> &'static str {
        match self {
            CheckStatus::Ok => "[OK]   ",
            CheckStatus::Warn => "[WARN] ",
            CheckStatus::Fail => "[FAIL] ",
        }
    }
}

/// 一项检查。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// 稳定的检查名（用于脚本/文档引用，不随文案改）。
    pub name: &'static str,
    /// 结果。
    pub status: CheckStatus,
    /// 一行详情。
    pub detail: String,
    /// 一行建议；`WARN`/`FAIL` 必须有。
    pub hint: Option<String>,
}

impl Check {
    /// 构造一个通过项。
    pub fn ok(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            status: CheckStatus::Ok,
            detail: detail.into(),
            hint: None,
        }
    }

    /// 构造一个告警项。
    pub fn warn(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name,
            status: CheckStatus::Warn,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }

    /// 构造一个失败项。
    pub fn fail(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name,
            status: CheckStatus::Fail,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }
}

/// 结果计数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// `OK` 数量。
    pub ok: usize,
    /// `WARN` 数量。
    pub warn: usize,
    /// `FAIL` 数量。
    pub fail: usize,
}

/// 统计各项结果。
pub fn summarize(checks: &[Check]) -> Summary {
    let mut summary = Summary::default();
    for check in checks {
        match check.status {
            CheckStatus::Ok => summary.ok += 1,
            CheckStatus::Warn => summary.warn += 1,
            CheckStatus::Fail => summary.fail += 1,
        }
    }
    summary
}

/// 由检查结果决定退出码：只有 `FAIL` 返回 1。
pub fn exit_code(checks: &[Check]) -> i32 {
    i32::from(summary_has_failure(checks))
}

fn summary_has_failure(checks: &[Check]) -> bool {
    checks.iter().any(|check| check.status == CheckStatus::Fail)
}

/// 渲染人类可读报告。末尾不带换行；调用方用 `write_line_stdout` 写出。
pub fn render_report(checks: &[Check]) -> String {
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
    let summary = summarize(checks);
    report.push_str(&format!(
        "\nSummary: {} OK, {} WARN, {} FAIL",
        summary.ok, summary.warn, summary.fail
    ));
    report
}

/// 渲染单行 JSON 报告，末尾不带换行。
pub fn render_json_report(checks: &[Check]) -> String {
    let audit = checks
        .iter()
        .find(|check| check.name == CONFIG_AUDIT_CHECK)
        .map_or_else(
            || json!({ "status": "warn", "detail": "config audit check was not collected" }),
            |check| json!({ "status": check.status.json_label(), "detail": check.detail }),
        );
    let watch = checks
        .iter()
        .find(|check| check.name == CONFIG_WATCH_CHECK)
        .map_or_else(
            || json!({ "status": "warn", "detail": "config watch check was not collected" }),
            |check| json!({ "status": check.status.json_label(), "detail": check.detail }),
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
    kiana_json::stringify(&json!({
        "ok": !summary_has_failure(checks),
        "checks": rows,
        "config": { "audit": audit, "watch": watch },
    }))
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
    /// 合并后的 `sessionDir`（已展开 `~`）；未设置时为 `None`。
    pub session_dir: Option<String>,
}

/// 只读探测两个 settings 文件。
///
/// 不调用 `SettingsManager::create*`：那条路径会创建 proper-lockfile 锁目录。这里把文件
/// 内容预置进 [`InMemorySettingsStorage`]，再走 `from_storage_with_options`，从而复用
/// `js_parse` → 迁移 → 宽松反序列化的真实语义，同时不写盘。
pub fn probe_settings(agent_dir: &Path, cwd: &Path) -> SettingsProbe {
    let global_read = read_text_file(&agent_dir.join("settings.json"));
    let project_read = read_text_file(&cwd.join(".kiana").join("settings.json"));

    let storage = InMemorySettingsStorage::new();
    if let Ok(Some(content)) = &global_read {
        let _ = seed_storage(&storage, SettingsScope::Global, content);
    }
    if let Ok(Some(content)) = &project_read {
        let _ = seed_storage(&storage, SettingsScope::Project, content);
    }
    let manager = SettingsManager::from_storage_with_options(
        Arc::new(storage),
        SettingsManagerCreateOptions {
            // 只为拿到“合并后的 sessionDir”；项目设置是否受信由真实启动流程判定。
            project_trusted: Some(true),
        },
    );
    let errors = manager.drain_errors();
    let session_dir = manager.get_session_dir();

    SettingsProbe {
        global: classify_settings_read(&global_read, &errors, SettingsScope::Global),
        project: classify_settings_read(&project_read, &errors, SettingsScope::Project),
        session_dir,
    }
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

/// `KIANA_SANDBOX_POLICY` 的分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxPolicyMode {
    /// 未设置：默认不沙箱。
    Unset,
    /// 显式关闭（`danger-full-access` 等）。
    ExplicitlyDisabled,
    /// 已启用（`read-only` / `workspace-write`）。
    Enabled,
    /// 无法识别的值：运行期 fail-closed。
    Invalid,
}

/// 沙箱探测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxInfo {
    /// 策略分类。
    pub policy_mode: SandboxPolicyMode,
    /// 原始策略值。
    pub policy_value: Option<String>,
    /// `KIANA_SANDBOX` 是否显式关闭沙箱。
    pub explicitly_disabled: bool,
    /// 实际选中的后端。
    pub backend: SandboxType,
    /// 后端是否可用（`SandboxManager::is_available`）。
    pub backend_available: bool,
    /// 找到的 `bwrap` 路径。
    pub bwrap_path: Option<PathBuf>,
    /// `bwrap --version` 的首行。
    pub bwrap_version: Option<String>,
    /// Linux Landlock ABI；不支持时为 `None`。
    pub landlock_abi: Option<u32>,
}

/// 沙箱检查：
/// - 显式关闭 → `OK`（用户已知情）；
/// - 策略已启用但后端不可用 → `FAIL`（运行期 `bash` 会 fail-closed）；
/// - 策略值非法 → `FAIL`（运行期同样 fail-closed）；
/// - 未配置策略 → `WARN`（默认不沙箱）。
pub fn evaluate_sandbox(info: &SandboxInfo) -> Check {
    let policy = info
        .policy_value
        .as_deref()
        .map(one_line)
        .unwrap_or_else(|| "(unset)".to_string());
    let bwrap = match (&info.bwrap_path, &info.bwrap_version) {
        (Some(path), Some(version)) => format!("bwrap={} ({})", path.display(), version),
        (Some(path), None) => format!("bwrap={} (version unknown)", path.display()),
        (None, _) => "bwrap=not found".to_string(),
    };
    let landlock = match info.landlock_abi {
        Some(abi) => format!("landlock=ABI {abi}"),
        None => "landlock=unavailable".to_string(),
    };
    let capabilities = format!("backend={}, {bwrap}, {landlock}", info.backend.as_str());

    if info.explicitly_disabled {
        return Check::ok(
            "sandbox",
            format!("sandbox explicitly disabled via KIANA_SANDBOX; {capabilities}"),
        );
    }
    match info.policy_mode {
        SandboxPolicyMode::ExplicitlyDisabled => Check::ok(
            "sandbox",
            format!(
                "sandbox policy explicitly disabled (KIANA_SANDBOX_POLICY={policy}); \
                 {capabilities}"
            ),
        ),
        SandboxPolicyMode::Invalid => Check::fail(
            "sandbox",
            format!(
                "unrecognized KIANA_SANDBOX_POLICY value {policy:?}; the sandbox will fail closed; \
                 {capabilities}"
            ),
            "use read-only, workspace-write, or danger-full-access (or KIANA_SANDBOX=none)",
        ),
        SandboxPolicyMode::Enabled => {
            if info.backend_available && info.backend != SandboxType::None {
                Check::ok("sandbox", format!("policy={policy}; {capabilities}"))
            } else {
                Check::fail(
                    "sandbox",
                    format!("policy={policy} is set but no usable backend; {capabilities}"),
                    "install bubblewrap, or set KIANA_SANDBOX=landlock / KIANA_SANDBOX=none",
                )
            }
        }
        SandboxPolicyMode::Unset => Check::warn(
            "sandbox",
            format!("no KIANA_SANDBOX_POLICY configured; commands run unsandboxed; {capabilities}"),
            "set KIANA_SANDBOX_POLICY=workspace-write to enable sandboxing",
        ),
    }
}

fn probe_sandbox(cwd: &Path) -> SandboxInfo {
    let policy_value = non_empty_env("KIANA_SANDBOX_POLICY");
    let normalized = policy_value
        .as_deref()
        .map(|value| value.trim().to_ascii_lowercase());
    let policy_mode = match normalized.as_deref() {
        None => SandboxPolicyMode::Unset,
        Some("danger-full-access" | "danger" | "none" | "off" | "disabled") => {
            SandboxPolicyMode::ExplicitlyDisabled
        }
        Some("read-only" | "readonly" | "workspace-write" | "workspace") => {
            SandboxPolicyMode::Enabled
        }
        Some(_) => SandboxPolicyMode::Invalid,
    };
    // 用实际策略探测后端：workspace-write 的受保护子路径会影响 Landlock 回退。
    let policy = match normalized.as_deref() {
        Some("workspace-write" | "workspace") => SandboxPolicy::workspace_write(cwd),
        _ => SandboxPolicy::read_only(),
    };
    let manager = SandboxManager::new(policy, cwd);
    let explicitly_disabled = non_empty_env("KIANA_SANDBOX").is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "none" | "off" | "disabled" | "false"
        )
    });
    let bwrap_path = resolve_bwrap_path();
    let bwrap_version = bwrap_path.as_deref().and_then(probe_bwrap_version);

    SandboxInfo {
        policy_mode,
        policy_value,
        explicitly_disabled,
        backend: manager.sandbox_type(),
        backend_available: manager.is_available(),
        bwrap_path,
        bwrap_version,
        landlock_abi: landlock_abi_version(),
    }
}

fn resolve_bwrap_path() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(explicit) = std::env::var_os("KIANA_BWRAP") {
        candidates.push(PathBuf::from(explicit));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            candidates.push(directory.join("bwrap"));
        }
    }
    candidates.into_iter().find_map(|candidate| {
        if is_executable(&candidate) {
            Some(std::fs::canonicalize(&candidate).unwrap_or(candidate))
        } else {
            None
        }
    })
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn probe_bwrap_version(path: &Path) -> Option<String> {
    let mut child = std::process::Command::new(path)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    // stdout 必须持续排空：即使 --version 输出超过 pipe 容量，也不能让子进程与
    // 等待退出的父进程互相阻塞。输出只保留有界的一小段用于报告。
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = std::io::Read::by_ref(&mut stdout)
            .take(64 * 1024)
            .read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + BWRAP_VERSION_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
    let output = reader.join().ok()?;
    let text = String::from_utf8_lossy(&output);
    let first_line = text.lines().next()?.trim();
    (!first_line.is_empty()).then(|| first_line.to_string())
}

#[cfg(target_os = "linux")]
fn landlock_abi_version() -> Option<u32> {
    // SAFETY: 按 man landlock_create_ruleset(2)，attr=NULL/size=0 加
    // LANDLOCK_CREATE_RULESET_VERSION(=1) 只查询 ABI，不创建 ruleset。
    let version = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            1u32,
        )
    };
    (version >= 1).then_some(version as u32)
}

#[cfg(not(target_os = "linux"))]
fn landlock_abi_version() -> Option<u32> {
    None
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
    let mut checks = Vec::new();
    checks.push(version_check());
    checks.push(evaluate_terminal(&TerminalInfo::detect()));

    let settings = probe_settings(agent_dir, cwd);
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

    checks.push(evaluate_sandbox(&probe_sandbox(cwd)));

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

const DOCTOR_USAGE: &str = "Usage: kiana doctor [--help] [--env] [--json]";

/// 帮助文本。
const DOCTOR_HELP: &str = "\
kiana doctor - read-only environment diagnostics

Usage:
  kiana doctor [--help]
  kiana doctor --env
  kiana doctor --json

Checks version/platform, terminal capabilities, settings/models/auth files, the
session directory, free disk space, the sandbox backend, recent crash records,
the rolling log setup, and the configuration audit log. Secrets are never printed.

--env lists registered environment variables, their origins, and masked values.
--json prints the check results as a single JSON object.

Exit code: 0 for --env or when every check is OK or WARN, 1 when any check FAILs.";

/// 在应用解析全局参数之前识别 doctor 命令。
pub fn is_doctor_command(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("doctor")
}

/// 执行 `kiana doctor`。调用方必须先用 [`is_doctor_command`] 判断。
pub async fn run_doctor_command(args: &[String], output: &Output) -> CliResult<i32> {
    let rest = args.get(1..).unwrap_or_default();
    let help = rest.iter().any(|arg| arg == "--help" || arg == "-h");
    let show_environment = rest.iter().any(|arg| arg == "--env");
    if (!help || show_environment)
        && let Some(unknown) = rest
            .iter()
            .find(|arg| !matches!(arg.as_str(), "" | "--env" | "--json" | "--help" | "-h"))
    {
        output.write_line_stderr(&format!("Error: unknown doctor argument: {unknown}"));
        output.write_line_stderr(DOCTOR_USAGE);
        return Ok(1);
    }
    if help {
        output.write_line_stdout(DOCTOR_HELP);
        return Ok(0);
    }
    if show_environment {
        output.write_stdout(&render_environment(&diagnostic_env_snapshot()));
        return Ok(0);
    }

    let agent_dir = get_agent_dir();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let checks = collect_checks(&agent_dir, &cwd).await;
    let report = if rest.iter().any(|arg| arg == "--json") {
        render_json_report(&checks)
    } else {
        render_report(&checks)
    };
    output.write_line_stdout(&report);
    Ok(exit_code(&checks))
}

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

    fn sandbox_info(policy_mode: SandboxPolicyMode) -> SandboxInfo {
        SandboxInfo {
            policy_mode,
            policy_value: Some("workspace-write".to_string()),
            explicitly_disabled: false,
            backend: SandboxType::LinuxBubblewrap,
            backend_available: true,
            bwrap_path: Some(PathBuf::from("/usr/bin/bwrap")),
            bwrap_version: Some("bubblewrap 0.11.0".to_string()),
            landlock_abi: Some(6),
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
    fn sandbox_evaluation_tracks_policy_and_backend_availability() {
        let mut info = sandbox_info(SandboxPolicyMode::Enabled);
        assert_eq!(evaluate_sandbox(&info).status, CheckStatus::Ok);

        info.backend = SandboxType::None;
        info.backend_available = false;
        let failed = evaluate_sandbox(&info);
        assert_eq!(failed.status, CheckStatus::Fail);
        assert!(failed.hint.is_some());

        let mut unset = sandbox_info(SandboxPolicyMode::Unset);
        unset.policy_value = None;
        unset.backend = SandboxType::None;
        unset.backend_available = false;
        assert_eq!(evaluate_sandbox(&unset).status, CheckStatus::Warn);

        let mut disabled = sandbox_info(SandboxPolicyMode::Enabled);
        disabled.explicitly_disabled = true;
        disabled.backend = SandboxType::None;
        disabled.backend_available = true;
        assert_eq!(evaluate_sandbox(&disabled).status, CheckStatus::Ok);

        let explicit_policy = sandbox_info(SandboxPolicyMode::ExplicitlyDisabled);
        assert_eq!(evaluate_sandbox(&explicit_policy).status, CheckStatus::Ok);

        let mut invalid = sandbox_info(SandboxPolicyMode::Invalid);
        invalid.policy_value = Some("bogus".to_string());
        assert_eq!(evaluate_sandbox(&invalid).status, CheckStatus::Fail);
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
        let report = render_report(&checks);
        assert!(report.starts_with("Kiana doctor (read-only)\n\n"));
        assert!(report.contains("[OK]   version: 1.0.0"));
        assert!(report.contains("[WARN] auth: not configured"));
        assert!(report.contains("       hint: set an API key"));
        assert!(report.contains("[FAIL] settings.global: invalid"));
        assert!(report.ends_with("Summary: 1 OK, 1 WARN, 1 FAIL"));
    }

    #[test]
    fn json_report_marks_missing_audit_check_as_warn() {
        let report = render_json_report(&[]);
        assert!(!report.contains('\n'));
        let report = kiana_json::parse(&report).unwrap();
        assert_eq!(
            report,
            json!({
                "ok": true,
                "checks": [],
                "config": {
                    "audit": {
                        "status": "warn",
                        "detail": "config audit check was not collected",
                    },
                    "watch": {
                        "status": "warn",
                        "detail": "config watch check was not collected",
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
        let report = kiana_json::parse(&render_json_report(&checks)).unwrap();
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
