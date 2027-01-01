//! 解析 doctor 的检查与导出选项，区分面向终端的诊断和无头输出。

use std::path::{Path, PathBuf};

use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_core::config::{get_agent_dir, offline_override_enabled};

use crate::cli::{CliResult, Output};

use kiana_session::doctor::{
    Bundle, CheckStatus, collect_checks_with_policy, collect_config_checks,
    collect_config_layers_with_policy, diagnostic_env_snapshot, exit_code, export_error,
    inactive_settings_check, render_environment, render_json_report_with_config, render_report,
};

const DOCTOR_USAGE: &str =
    "Usage: kiana doctor [--help] [--env] [--json] [--strict] [--bundle <path> | --bundle-preview]";

/// 帮助文本。
const DOCTOR_HELP: &str = "\
kiana doctor - read-only environment diagnostics

Usage:
  kiana doctor [--help]
  kiana doctor --env
  kiana doctor --cloud-capabilities
  kiana doctor --json [--strict]
  kiana doctor --strict
  kiana doctor --bundle <path>
  kiana doctor --bundle-preview [--bundle <path>]

Checks version/platform, terminal capabilities, settings/models/auth files, the
session directory, free disk space, the sandbox backend, recent crash records,
the rolling log setup, and the configuration audit log. Secrets are never printed.

--env lists registered environment variables, their origins, and masked values.
--cloud-capabilities queries the configured account service for enabled and disabled features.
--json prints the check results as a single JSON object.
--offline skips network checks.
--strict exits with 1 on any warning or failure.
--bundle writes a redacted ZIP archive to a new path.
--bundle-preview prints the ZIP entry list and redaction counts as JSON without writing.
Bundle modes gather diagnostics offline. A successful export or preview exits with 0.

Exit code: 0 for --env or when every check is OK or WARN, 1 when any check FAILs.";

/// 在应用解析全局参数之前识别 doctor 命令。
pub fn is_doctor_command(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("doctor")
}

/// 执行 `kiana doctor`。调用方必须先用 [`is_doctor_command`] 判断。
pub async fn run_doctor_command(args: &[String], output: &Output) -> CliResult<i32> {
    run_doctor_command_with_policy(args, SettingsLoadPolicy::default(), output).await
}

pub(crate) async fn run_doctor_command_with_policy(
    args: &[String],
    policy: SettingsLoadPolicy,
    output: &Output,
) -> CliResult<i32> {
    match render_doctor(
        args.get(1..).unwrap_or_default(),
        is_doctor_command(args),
        policy,
    )
    .await
    {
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
    render_headless_doctor_with_policy(rest, SettingsLoadPolicy::default()).await
}

pub(crate) async fn render_headless_doctor_with_policy(
    rest: &[String],
    policy: SettingsLoadPolicy,
) -> Result<(String, i32), String> {
    render_doctor(rest, false, policy).await
}

async fn render_doctor(
    rest: &[String],
    allow_export: bool,
    policy: SettingsLoadPolicy,
) -> Result<(String, i32), String> {
    let agent_dir = get_agent_dir();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    render_doctor_at(rest, allow_export, policy, &agent_dir, &cwd).await
}

pub(crate) async fn render_doctor_at(
    rest: &[String],
    allow_export: bool,
    policy: SettingsLoadPolicy,
    agent_dir: &Path,
    cwd: &Path,
) -> Result<(String, i32), String> {
    if matches!(rest, [flag] if flag == "--cloud-capabilities") {
        let report = match kiana_config::cloud::cloud_origin() {
            Ok(Some(origin)) => kiana_core::cloud_capabilities::discover_at(&origin).await,
            Ok(None) | Err(_) => None,
        };
        let report = report.map_or_else(
            || "Cloud capabilities unavailable (offline, unconfigured, or legacy service).".into(),
            |manifest| kiana_json::stringify_native(&serde_json::json!(manifest)),
        );
        return Ok((format!("{report}\n"), 0));
    }
    let help = rest.iter().any(|arg| arg == "--help" || arg == "-h");
    let show_environment = rest.iter().any(|arg| arg == "--env");
    if rest.iter().any(|arg| {
        matches!(arg.as_str(), "--bundle" | "--bundle-preview") || arg.starts_with("--bundle=")
    }) {
        if help {
            return Ok((format!("{DOCTOR_HELP}\n"), 0));
        }
        let mode = parse_bundle_mode(rest)?;
        if matches!(mode, BundleMode::Export(_)) && !allow_export {
            return Err(
                "Error: run `kiana doctor --bundle <path>` directly to export a ZIP".into(),
            );
        }
        let bundle = Bundle::collect_with_policy(agent_dir, cwd, &[], policy).await;
        return match mode {
            BundleMode::Preview => Ok((
                format!("{}\n", kiana_json::js_object::stringify(&bundle.preview())),
                0,
            )),
            BundleMode::Export(path) => {
                bundle.write_zip(path).map_err(export_error)?;
                Ok(("Redacted doctor bundle written (ZIP).\n".into(), 0))
            }
        };
    }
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

    let offline = offline_override_enabled() || rest.iter().any(|arg| arg == "--offline");
    let checks = collect_checks_with_policy(agent_dir, cwd, offline, policy).await;
    let layers = collect_config_layers_with_policy(agent_dir, cwd, policy);
    let mut config_checks = collect_config_checks(agent_dir);
    config_checks.push(inactive_settings_check(&layers));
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

#[derive(Debug)]
enum BundleMode<'a> {
    Preview,
    Export(&'a Path),
}

fn parse_bundle_mode(args: &[String]) -> Result<BundleMode<'_>, String> {
    let mut args = args.iter().map(String::as_str);
    let mut destination = None;
    let mut preview = false;
    while let Some(arg) = args.next() {
        let path = match arg {
            "--bundle" => args.next().filter(|path| !path.starts_with('-')),
            "--bundle-preview" if !preview => {
                preview = true;
                continue;
            }
            "--offline" => continue,
            arg if arg.starts_with("--bundle=") => arg.strip_prefix("--bundle="),
            _ => {
                return Err(format!(
                    "Error: unsupported or duplicate doctor bundle option\n{DOCTOR_USAGE}"
                ));
            }
        }
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("Error: --bundle requires a destination path\n{DOCTOR_USAGE}"))?;
        if destination.replace(Path::new(path)).is_some() {
            return Err(format!(
                "Error: --bundle may only be used once\n{DOCTOR_USAGE}"
            ));
        }
    }
    if preview {
        Ok(BundleMode::Preview)
    } else {
        let path =
            destination.ok_or_else(|| format!("Error: missing bundle path\n{DOCTOR_USAGE}"))?;
        Ok(BundleMode::Export(path))
    }
}

pub use render_headless_doctor as run_doctor_for_headless;
