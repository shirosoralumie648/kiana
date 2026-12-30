//! `kiana doctor`：环境自检、脱敏预览与显式 ZIP 导出。
//!
//! TS 源：无。TS 参照实现没有总诊断命令（见 `docs/wiki/user/troubleshooting.md`）；本模块是
//! Kiana Native 新增的用户支持入口。
//!
//! # 为什么是只读的
//!
//! 用户通常在“已经出问题”的时候运行本命令，此时任何写盘都可能扩大故障面：迁移会改写旧
//! 文件、`SettingsManager::create*` 会为外部可改的 `settings.json` 加锁、日志初始化会创建
//! 日志目录。因此 `doctor` 在 应用入口 中于迁移、设置加载与日志初始化
//! **之前**短路，并且：
//!
//! - 设置与模型检查沿用运行期的加载语义（`SettingsManager` + `InMemorySettingsStorage`、
//!   `ModelConfig::load`），不加文件锁、不写回；
//! - [`ConfigLayerView`](kiana_config::settings::ConfigLayerView) 从只读文件句柄加载原始配置，用于计算层级指纹
//!   与报告严格诊断；
//! - 会话目录与日志目录的可写性用 `access(2)` 判断，不创建探针文件；
//! - 磁盘余量用 `statvfs(2)` 读取；
//! - 沙箱检查复用会话的解析器与后端探测，只用于报告实际执行策略。
//! - 指定 `--bundle <path>` 时才写出脱敏归档，`--bundle-preview` 只显示清单与统计。
//!
//! # 隐私
//!
//! `auth.json` 的值只用于计数与判断“是否配置”，**从不进入**报告、日志或错误文案；
//! 解析失败也只报告“不是合法 JSON”，不携带原始输入片段。`crashes.json` 只报告条数，
//! 不读取或打印记录内容。`settings.json` / `models.json` 的加载错误原文可能引用文件
//! 片段（V8 的 excerpt、serde 的字符串值），报告只保留错误类别、字段路径与位置
//! （见 `sanitize_error_text`）。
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

use std::path::{Path, PathBuf};

use kiana_config::logging;
use kiana_config::settings::layers::ConfigLayers;
use kiana_core::config::ENV_SESSION_DIR;
use kiana_resources::crash_log::crash_log_path;
use serde_json::Value;

mod bundle;
mod config_checks;
mod credentials;
mod environment;
mod error_codes;
mod health;
mod logs;
mod protocol_fixture;
mod report;
mod system_checks;

pub use bundle::{Bundle, export_error};
pub use config_checks::{
    AuthState, ConfigFileState, ModelsState, SettingsProbe, collect_config_checks,
    collect_config_layers, collect_config_layers_with_policy, evaluate_auth, evaluate_config_file,
    evaluate_models, inactive_settings_check, probe_settings,
};
pub use environment::{
    TerminalInfo, diagnostic_env_snapshot, evaluate_terminal, render_environment, version_check,
};
pub use kiana_core::doctor::{
    Check, CheckStatus, Summary, exit_code, summarize, summary_has_failure,
};
pub use report::{
    render_config_layers, render_json_report, render_json_report_with_config, render_report,
};
pub use system_checks::{
    CrashState, MIN_FREE_DISK_BYTES, PathInfo, SandboxCheck, Writability, evaluate_crashes,
    evaluate_disk, evaluate_logging, evaluate_sandbox, evaluate_session_dir, format_bytes,
    resolve_session_dir,
};

use config_checks::{probe_auth, probe_models, probe_settings_and_layers};
use environment::non_empty_env;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use protocol_fixture::probe_work_protocol_fixture;
use system_checks::{free_bytes, probe_crashes, probe_sandbox};

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
const CONFIG_AUDIT_CHECK: &str = "config.audit";
const CONFIG_WATCH_CHECK: &str = "config.watch";
const CONFIG_INACTIVE_CHECK: &str = "config.inactive";

/// 按固定顺序收集所有检查。`agent_dir` 与 `cwd` 由调用方解析后传入，便于测试。
pub async fn collect_checks(agent_dir: &Path, cwd: &Path) -> Vec<Check> {
    collect_checks_with_offline(agent_dir, cwd, false).await
}

pub async fn collect_checks_with_offline(
    agent_dir: &Path,
    cwd: &Path,
    offline: bool,
) -> Vec<Check> {
    collect_checks_with_policy(agent_dir, cwd, offline, SettingsLoadPolicy::default()).await
}

pub async fn collect_checks_with_policy(
    agent_dir: &Path,
    cwd: &Path,
    offline: bool,
    policy: SettingsLoadPolicy,
) -> Vec<Check> {
    collect_checks_and_config(agent_dir, cwd, offline, policy)
        .await
        .0
}

async fn collect_checks_and_config(
    agent_dir: &Path,
    cwd: &Path,
    offline: bool,
    policy: SettingsLoadPolicy,
) -> (Vec<Check>, ConfigLayers) {
    let mut checks = Vec::new();
    checks.push(version_check());
    checks.push(evaluate_terminal(&TerminalInfo::detect()));

    let (settings, config_layers) = probe_settings_and_layers(agent_dir, cwd, policy);
    if !policy.skip_user_project_local {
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
    }

    // 只检查当前目录下固定的文件名，不查 PATH、不遍历目录、不加载项目代码。
    if settings.project_trusted {
        let project = cwd.to_owned();
        match tokio::task::spawn_blocking(move || health::prettier_check(&project)).await {
            Ok(check) => checks.extend(check),
            Err(_) => kiana_core::tracing::debug!("doctor skipped Prettier after worker failure"),
        }
    }

    let models_path = agent_dir.join("models.json");
    let models_state = probe_models(&models_path).await;
    checks.push(evaluate_models(&models_path, &models_state));

    let auth_path = agent_dir.join("auth.json");
    let auth_state = probe_auth(&auth_path);
    checks.push(evaluate_auth(&auth_path, &auth_state));

    let session_dir = resolve_session_dir(
        non_empty_env(ENV_SESSION_DIR).as_deref(),
        settings.session_dir.as_deref(),
        &agent_dir.join("sessions"),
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

    let config = config_layers.resolve().ok();
    let telemetry_reason =
        telemetry_disabled_reason(config.as_ref().map(|config| config.value()), offline);
    checks.push(classify(
        &probe_updates_with_offline(agent_dir, &config_layers, offline).await,
    ));
    checks.push(classify_telemetry(
        telemetry_reason.is_none(),
        telemetry_reason,
        None,
    ));
    checks.push(probe_work_protocol_fixture());
    (checks, config_layers)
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
    let install_writable = kiana_core::updates::process_install_root().map_or(Ok(()), |root| {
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
        offline: offline || kiana_core::config::offline_override_enabled(),
        offline_env: offline_env.as_deref(),
        skip_env: skip.as_deref(),
        is_source_build: source_build,
        api_base_url: is_version_check_configured().then_some("configured"),
        check_enabled,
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
        probe.latest_version =
            kiana_core::updates::normalize_release_version(&cache.latest_version)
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
                .and_then(|version| kiana_core::updates::normalize_release_version(version).ok())
                .map(str::to_owned);
        }
        Err(error) => probe.network_error = Some(format_version_check_error(&error)),
    }
    probe
}

pub fn telemetry_disabled_reason(value: Option<&Value>, offline: bool) -> Option<&'static str> {
    telemetry_policy(
        value,
        offline || kiana_core::config::offline_override_enabled(),
        &|name| std::env::var(name).ok(),
    )
}

fn telemetry_policy(
    value: Option<&Value>,
    offline: bool,
    env: &impl Fn(&str) -> Option<String>,
) -> Option<&'static str> {
    use kiana_telemetry::otel::settings::{TelemetrySettings, export_enabled, recording_enabled};
    let flag = |key| value.and_then(|v| v.pointer(key)).and_then(Value::as_bool);
    // Use the exporter’s actual environment parser, including explicit
    // opt-outs and unrecognized KIANA_TELEMETRY values.
    let settings = TelemetrySettings {
        offline: offline || flag("/telemetry/offline").unwrap_or(false),
        ..Default::default()
    };
    if settings.offline
        || !export_enabled(&settings, &|key| {
            if key == "KIANA_OFFLINE" {
                env(key)
            } else {
                None
            }
        })
    {
        Some("offline")
    } else if !recording_enabled(&settings, env) {
        Some("environment")
    } else if flag("/telemetry/enabled") == Some(false) {
        Some("settings")
    } else {
        None
    }
}

#[test]
fn telemetry_diagnosis_matches_exporter_switches() {
    for (name, value, expected) in [
        ("OTEL_SDK_DISABLED", "1", Some("environment")),
        ("OTEL_SDK_DISABLED", "on", Some("environment")),
        ("KIANA_TELEMETRY", "false", Some("environment")),
        ("KIANA_TELEMETRY", "unknown", Some("environment")),
        ("KIANA_OFFLINE", "0", None),
        ("KIANA_OFFLINE", "yes", Some("offline")),
        ("KIANA_TELEMETRY", "true", None),
    ] {
        assert_eq!(
            telemetry_policy(None, false, &|key| (key == name).then(|| value.to_owned())),
            expected
        );
    }
    let settings = serde_json::json!({"telemetry":{"offline":true}});
    assert_eq!(
        telemetry_policy(Some(&settings), false, &|_| None),
        Some("offline")
    );
}

pub fn classify_telemetry(
    enabled: bool,
    disabled_reason: Option<&str>,
    last_error: Option<&str>,
) -> Check {
    if let Some(error) = last_error {
        return Check::warn(
            "telemetry",
            one_line(error),
            "check the telemetry exporter configuration",
        );
    }
    if let Some(reason) = disabled_reason {
        // Respect intentional opt-outs while still surfacing exporter errors.
        if matches!(reason, "offline" | "settings" | "environment") {
            return Check::ok("telemetry", format!("disabled ({reason})"));
        }
        return Check::warn(
            "telemetry",
            format!("disabled ({reason})"),
            "check telemetry settings if you expected exports",
        );
    }
    if enabled {
        Check::ok("telemetry", "enabled")
    } else {
        Check::warn("telemetry", "disabled", "check the telemetry settings")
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

#[cfg(test)]
#[path = "doctor/tests/mod.rs"]
mod tests;
