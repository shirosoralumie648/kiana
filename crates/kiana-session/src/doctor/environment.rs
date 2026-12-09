//! Inspects terminal metadata and renders registered environment variables.

use std::collections::BTreeMap;
use std::io::IsTerminal;

use kiana_config::settings::env::EnvSnapshot;
use kiana_config::settings::env_registry::{EnvClass, env_internal_family, env_registry};

use super::Check;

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

pub(super) fn non_empty_env(name: &str) -> Option<String> {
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
pub fn diagnostic_env_snapshot() -> EnvSnapshot {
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

pub fn render_environment(snapshot: &EnvSnapshot) -> String {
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
