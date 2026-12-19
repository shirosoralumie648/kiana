//! Probes the filesystem, runtime logging, and sandbox capabilities.

#[cfg(unix)]
use std::ffi::CString;
use std::path::{Path, PathBuf};

use kiana_config::logging;
use kiana_config::settings::DiagnosticKind;
use kiana_config::settings::layers::{ConfigLayerSource, ConfigLayers};
use kiana_core::config::expand_tilde_path;
use kiana_policy::{PermissionEngine, PermissionFlags, PermissionMode};
use serde_json::Value;

use crate::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolveInputs, SandboxResolveSource,
    SandboxSessionOverride, SandboxStatus, resolve_sandbox,
};

use super::{Check, CheckStatus, one_line};

/// Warn when less than one GiB remains for session storage.
pub const MIN_FREE_DISK_BYTES: u64 = 1024 * 1024 * 1024;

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

pub(super) fn probe_crashes(path: &Path) -> CrashState {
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
    } else if unconfigured && status.available {
        detail.push_str("; 使用默认沙箱配置");
        Check::ok("sandbox", detail)
    } else if unconfigured {
        // A missing backend is still actionable even with default settings.
        Check::warn("sandbox", detail, unavailable_hint)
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

pub(super) fn probe_sandbox(layers: &ConfigLayers, cwd: &Path) -> SandboxCheck {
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
#[allow(clippy::unnecessary_cast, reason = "varies by Unix ABI")]
pub(super) fn free_bytes(path: &Path) -> Option<u64> {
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
pub(super) fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

// ---------------------------------------------------------------------------
// 汇总
// ---------------------------------------------------------------------------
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
