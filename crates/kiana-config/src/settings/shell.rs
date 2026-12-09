//! `shell.*` 设置：从原始 JSON 解析出生效值，并对非法值给出诊断。

use std::path::{Path, PathBuf};

use kiana_core::paths::{PathInputOptions, normalize_path};
use kiana_json::is_js_integer;
use serde_json::Value;

use super::diagnostics::{DiagnosticKind, SettingsDiagnostic};
use super::strict::FieldSchema;

// 默认值与上限取自 ClaudeCode 的 utils/timeouts.ts 与 utils/shell/outputLimits.ts。
const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const MAX_TIMEOUT_MS: u64 = 600_000;
const DEFAULT_MAX_OUTPUT_CHARS: u64 = 30_000;
const MAX_OUTPUT_CHARS: u64 = 150_000;

const PROTOCOL_MAX_TIMEOUT_MS: u64 = 2_147_483_647;
const MIN_OUTPUT_CHARS: u64 = 1_000;
const SNAPSHOT_TIMEOUT_MS: u64 = 10_000;
const MIN_SNAPSHOT_TIMEOUT_MS: u64 = 100;
const MAX_SNAPSHOT_TIMEOUT_MS: u64 = 60_000;

pub(super) fn shell_schema() -> FieldSchema {
    FieldSchema::object_open([
        ("path", FieldSchema::string()),
        ("commandPrefix", FieldSchema::string()),
        ("login", FieldSchema::boolean()),
        ("persistCwd", FieldSchema::boolean()),
        ("defaultTimeoutMs", FieldSchema::number()),
        ("maxTimeoutMs", FieldSchema::number()),
        ("maxOutputChars", FieldSchema::number()),
        (
            "snapshot",
            FieldSchema::object_open([
                ("enabled", FieldSchema::boolean()),
                ("dir", FieldSchema::string()),
                ("timeoutMs", FieldSchema::number()),
            ]),
        ),
    ])
}

/// 生效的 `shell.*` 设置；非法字段已逐个回落为默认值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSettings {
    /// `shell.path`，已做 `~` 展开；空串保留为 `Some("")`，由调用方视为未设置。
    pub path: Option<String>,
    /// `shell.commandPrefix`，拼在每条命令之前。
    pub command_prefix: Option<String>,
    /// `shell.login`：是否以 login shell 启动。
    pub login: bool,
    /// `shell.persistCwd`：是否在命令之间保留工作目录。
    pub persist_cwd: bool,
    /// `shell.defaultTimeoutMs`：调用方未指定超时时使用，不超过 `max_timeout_ms`。
    pub default_timeout_ms: u64,
    /// `shell.maxTimeoutMs`：单条命令允许的最大超时。
    pub max_timeout_ms: u64,
    /// `shell.maxOutputChars`：返回给模型的输出字符上限。
    pub max_output_chars: u64,
    /// `shell.snapshot.*`。
    pub snapshot: ShellSnapshotSettings,
}

/// 生效的 `shell.snapshot.*` 设置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSnapshotSettings {
    /// `shell.snapshot.enabled`：是否启用 shell 环境快照。
    pub enabled: bool,
    /// `shell.snapshot.dir`：快照目录，默认 `<agent_dir>/shell-snapshots`。
    pub dir: PathBuf,
    /// `shell.snapshot.timeoutMs`：生成快照的超时。
    pub timeout_ms: u64,
}

impl ShellSettings {
    /// 全部取默认值；`agent_dir` 只用于推出快照目录。
    pub fn defaults(agent_dir: &Path) -> Self {
        Self {
            path: None,
            command_prefix: None,
            login: false,
            persist_cwd: true,
            default_timeout_ms: DEFAULT_TIMEOUT_MS,
            max_timeout_ms: MAX_TIMEOUT_MS,
            max_output_chars: DEFAULT_MAX_OUTPUT_CHARS,
            snapshot: ShellSnapshotSettings {
                enabled: true,
                dir: agent_dir.join("shell-snapshots"),
                timeout_ms: SNAPSHOT_TIMEOUT_MS,
            },
        }
    }
}

/// 校验数值范围与跨字段约束（default 不得超过 max 等），每个非法项产生一条 Warning。
///
/// 纯函数，不修改输入；回落默认值由解析流程负责。
pub fn validate_shell_settings(settings: &ShellSettings) -> Vec<SettingsDiagnostic> {
    let mut diagnostics = Vec::new();
    if settings.default_timeout_ms == 0 {
        diagnostics.push(warning("shell.defaultTimeoutMs must be > 0"));
    } else if settings.max_timeout_ms > 0 && settings.default_timeout_ms > settings.max_timeout_ms {
        diagnostics.push(warning(
            "shell.defaultTimeoutMs must be <= shell.maxTimeoutMs",
        ));
    }

    if settings.max_timeout_ms == 0 {
        diagnostics.push(warning("shell.maxTimeoutMs must be > 0"));
    } else if settings.max_timeout_ms > PROTOCOL_MAX_TIMEOUT_MS {
        diagnostics.push(warning(format!(
            "shell.maxTimeoutMs must be <= {PROTOCOL_MAX_TIMEOUT_MS}"
        )));
    }

    if settings.max_output_chars < MIN_OUTPUT_CHARS {
        diagnostics.push(warning(format!(
            "shell.maxOutputChars must be >= {MIN_OUTPUT_CHARS}"
        )));
    } else if settings.max_output_chars > MAX_OUTPUT_CHARS {
        diagnostics.push(warning(format!(
            "shell.maxOutputChars must be <= {MAX_OUTPUT_CHARS}"
        )));
    }

    if settings.snapshot.timeout_ms < MIN_SNAPSHOT_TIMEOUT_MS {
        diagnostics.push(warning(format!(
            "shell.snapshot.timeoutMs must be >= {MIN_SNAPSHOT_TIMEOUT_MS}"
        )));
    } else if settings.snapshot.timeout_ms > MAX_SNAPSHOT_TIMEOUT_MS {
        diagnostics.push(warning(format!(
            "shell.snapshot.timeoutMs must be <= {MAX_SNAPSHOT_TIMEOUT_MS}"
        )));
    }
    if settings.snapshot.dir.as_os_str().is_empty() {
        diagnostics.push(warning("shell.snapshot.dir must be a non-empty path"));
    }
    diagnostics
}

pub(crate) fn parse_shell_settings(
    raw: Option<&Value>,
    agent_dir: &Path,
) -> (ShellSettings, Vec<SettingsDiagnostic>) {
    let mut settings = ShellSettings::defaults(agent_dir);
    let Some(raw) = raw else {
        return (settings, Vec::new());
    };
    let Some(object) = raw.as_object() else {
        return (settings, vec![warning("shell must be an object")]);
    };

    let mut diagnostics = Vec::new();
    let mut default_timeout_has_type_error = false;
    for (key, value) in object {
        let path = format!("shell.{key}");
        let diagnostics = &mut diagnostics;
        match key.as_str() {
            "path" => {
                settings.path = read_field(value.as_str(), &path, "a string", diagnostics)
                    .map(normalize_shell_path);
            }
            "commandPrefix" => {
                settings.command_prefix =
                    read_field(value.as_str(), &path, "a string", diagnostics).map(str::to_owned);
            }
            "login" => {
                settings.login = read_field(value.as_bool(), &path, "a boolean", diagnostics)
                    .unwrap_or(settings.login);
            }
            "persistCwd" => {
                settings.persist_cwd = read_field(value.as_bool(), &path, "a boolean", diagnostics)
                    .unwrap_or(settings.persist_cwd);
            }
            "defaultTimeoutMs" => match read_integer_field(value, &path, diagnostics) {
                Some(timeout_ms) => settings.default_timeout_ms = timeout_ms,
                None => default_timeout_has_type_error = true,
            },
            "maxTimeoutMs" => {
                settings.max_timeout_ms = read_integer_field(value, &path, diagnostics)
                    .unwrap_or(settings.max_timeout_ms);
            }
            "maxOutputChars" => {
                settings.max_output_chars = read_integer_field(value, &path, diagnostics)
                    .unwrap_or(settings.max_output_chars);
            }
            "snapshot" => parse_snapshot(value, &mut settings.snapshot, diagnostics),
            _ => diagnostics.push(warning(format!("{path} is not a recognized setting"))),
        }
    }

    // 已因类型错误报过诊断的值不再重复报；回落后的默认值仍须遵守 max 上限。
    if default_timeout_has_type_error && settings.max_timeout_ms > 0 {
        settings.default_timeout_ms = settings.default_timeout_ms.min(settings.max_timeout_ms);
    }
    diagnostics.extend(validate_shell_settings(&settings));

    if !(1..=PROTOCOL_MAX_TIMEOUT_MS).contains(&settings.max_timeout_ms) {
        settings.max_timeout_ms = MAX_TIMEOUT_MS;
    }
    if !(1..=settings.max_timeout_ms).contains(&settings.default_timeout_ms) {
        settings.default_timeout_ms = DEFAULT_TIMEOUT_MS.min(settings.max_timeout_ms);
    }
    if !(MIN_OUTPUT_CHARS..=MAX_OUTPUT_CHARS).contains(&settings.max_output_chars) {
        settings.max_output_chars = DEFAULT_MAX_OUTPUT_CHARS;
    }
    if !(MIN_SNAPSHOT_TIMEOUT_MS..=MAX_SNAPSHOT_TIMEOUT_MS).contains(&settings.snapshot.timeout_ms)
    {
        settings.snapshot.timeout_ms = SNAPSHOT_TIMEOUT_MS;
    }
    if settings.snapshot.dir.as_os_str().is_empty() {
        settings.snapshot.dir = agent_dir.join("shell-snapshots");
    }

    (settings, diagnostics)
}

fn parse_snapshot(
    value: &Value,
    snapshot: &mut ShellSnapshotSettings,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) {
    let Some(object) = value.as_object() else {
        diagnostics.push(warning("shell.snapshot must be an object"));
        return;
    };
    for (key, value) in object {
        let path = format!("shell.snapshot.{key}");
        match key.as_str() {
            "enabled" => {
                snapshot.enabled = read_field(value.as_bool(), &path, "a boolean", diagnostics)
                    .unwrap_or(snapshot.enabled);
            }
            "dir" => {
                if let Some(dir) = read_field(value.as_str(), &path, "a string", diagnostics) {
                    snapshot.dir = PathBuf::from(normalize_shell_path(dir));
                }
            }
            "timeoutMs" => {
                snapshot.timeout_ms =
                    read_integer_field(value, &path, diagnostics).unwrap_or(snapshot.timeout_ms);
            }
            _ => diagnostics.push(warning(format!("{path} is not a recognized setting"))),
        }
    }
}

pub(crate) fn normalize_shell_path(value: &str) -> String {
    if value.is_empty() {
        String::new()
    } else {
        normalize_path(value, &PathInputOptions::default())
    }
}

fn read_field<T>(
    value: Option<T>,
    path: &str,
    expected: &str,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> Option<T> {
    if value.is_none() {
        diagnostics.push(warning(format!("{path} must be {expected}")));
    }
    value
}

fn read_integer_field(
    value: &Value,
    path: &str,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> Option<u64> {
    read_field(
        nonnegative_integer(value),
        path,
        "a non-negative integer",
        diagnostics,
    )
}

pub(super) fn nonnegative_integer(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        let number = value.as_f64()?;
        // u64::MAX 转成浮点会向上取整为 2^64，所以用开区间。
        (is_js_integer(number) && (0.0..u64::MAX as f64).contains(&number)).then_some(number as u64)
    })
}

pub(super) fn warning(message: impl Into<String>) -> SettingsDiagnostic {
    SettingsDiagnostic {
        kind: DiagnosticKind::Warning,
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repaired_timeout_pair_stays_in_range() {
        let cases = [
            (json!(0), json!(10), 10, 10),
            (json!("invalid"), json!(10), 10, 10),
            (json!(700_000), json!(0), 120_000, 600_000),
            (json!(700_000), json!(2_147_483_648_u64), 120_000, 600_000),
        ];
        for (default, max, expected_default, expected_max) in cases {
            let raw = json!({ "defaultTimeoutMs": default, "maxTimeoutMs": max });
            let (settings, diagnostics) = parse_shell_settings(Some(&raw), Path::new("agent"));
            assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
            assert_eq!(settings.default_timeout_ms, expected_default);
            assert_eq!(settings.max_timeout_ms, expected_max);
            assert!(validate_shell_settings(&settings).is_empty());
        }
    }

    #[test]
    fn numbers_use_integer_value_and_representable_range() {
        assert_eq!(nonnegative_integer(&json!(-0.0)), Some(0));
        assert_eq!(nonnegative_integer(&json!(3.0)), Some(3));
        assert_eq!(nonnegative_integer(&json!(u64::MAX)), Some(u64::MAX));
        assert_eq!(nonnegative_integer(&json!(u64::MAX as f64)), None);
        assert_eq!(nonnegative_integer(&json!(3.5)), None);
        assert_eq!(nonnegative_integer(&json!("3")), None);
    }
}
