use super::*;
use crate::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolveInputs, SandboxSessionOverride,
};
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_policy::PermissionMode;

fn path_info(path: &str, exists: bool, is_dir: bool, writable: Writability) -> PathInfo {
    PathInfo {
        path: PathBuf::from(path),
        exists,
        is_dir,
        writable,
    }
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
