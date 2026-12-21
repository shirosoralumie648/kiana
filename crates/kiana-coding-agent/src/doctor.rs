//! CLI entry points for the shared doctor diagnostics.

mod command;

pub use command::{
    is_doctor_command, render_headless_doctor, run_doctor_command, run_doctor_for_headless,
};
pub(crate) use command::{
    render_doctor_at, render_headless_doctor_with_policy, run_doctor_command_with_policy,
};
pub use kiana_session::doctor::{
    AuthState, Check, CheckStatus, ConfigFileState, CrashState, MIN_FREE_DISK_BYTES, ModelsState,
    PathInfo, SandboxCheck, SettingsProbe, Summary, TerminalInfo, UpdateProbe, Writability,
    classify, collect_checks, collect_checks_with_offline, collect_config_checks,
    collect_config_layers, evaluate_auth, evaluate_config_file, evaluate_crashes, evaluate_disk,
    evaluate_logging, evaluate_models, evaluate_sandbox, evaluate_session_dir, evaluate_terminal,
    exit_code, format_bytes, probe_settings, probe_updates, render_config_layers,
    render_json_report, render_report, resolve_session_dir, summarize, summary_has_failure,
    version_check,
};

pub fn classify_telemetry(snapshot: &crate::ops_status::OpsStatusSnapshot) -> Check {
    let telemetry = &snapshot.telemetry;
    kiana_session::doctor::classify_telemetry(
        telemetry.enabled,
        telemetry.disabled_reason.as_deref(),
        telemetry.last_error.as_deref(),
    )
}
