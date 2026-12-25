use crate::ops_support;

use std::io;
use std::path::Path;

use kiana_coding_agent::doctor::{
    CheckStatus, UpdateProbe, classify, classify_telemetry, collect_checks,
};
use kiana_coding_agent::ops_status::OpsStatusSnapshot;
use kiana_config::settings::layers::ConfigLayers;
use ops_support::{Workspace, code, json_output, run};

fn probe() -> UpdateProbe {
    UpdateProbe {
        current_version: "1.0.0".into(),
        latest_version: Some("1.0.1".into()),
        network_error: None,
        skipped: None,
        install_writable: Ok(()),
    }
}

#[test]
fn classify_matrix() {
    let probes = [
        probe(),
        UpdateProbe {
            network_error: Some("HTTP 500".into()),
            ..probe()
        },
        UpdateProbe {
            install_writable: Err(io::Error::new(io::ErrorKind::PermissionDenied, "locked")),
            ..probe()
        },
    ];
    let checks = probes.each_ref().map(classify);
    assert_eq!(
        checks.each_ref().map(|check| check.status),
        [CheckStatus::Ok, CheckStatus::Warn, CheckStatus::Fail]
    );
    insta::assert_snapshot!(
        "classify",
        checks
            .iter()
            .map(|check| format!(
                "{} {}\n{}",
                check.status.label(),
                check.detail,
                check.hint.as_deref().unwrap_or("")
            ))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[tokio::test]
async fn network_error_is_warn() {
    let w = Workspace::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    // Copy the binary away from Cargo's build directory so source-build policy is not in effect.
    let exe = w.cwd.join(if cfg!(windows) {
        "doctor.exe"
    } else {
        "doctor"
    });
    std::fs::copy(env!("CARGO_BIN_EXE_kiana"), &exe).unwrap();
    let template = w.command();
    let mut cmd = std::process::Command::new(exe);
    cmd.env_clear()
        .envs(template.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))))
        .env_remove("KIANA_OFFLINE")
        .env("KIANA_API_BASE_URL", &closed_url)
        .current_dir(&w.cwd)
        .args(["doctor", "--json"]);
    let output = tokio::task::spawn_blocking(move || run(&mut cmd))
        .await
        .unwrap();
    code(&output, 0);
    let report = json_output(&output);
    assert_eq!(report["checks"][11]["status"], "warn", "{report}");
    assert!(
        report["checks"][11]["detail"]
            .as_str()
            .unwrap()
            .contains("version check failed"),
        "{report}"
    );
}

#[test]
fn telemetry_check_status() {
    let mut status = OpsStatusSnapshot::collect(
        Path::new("agent"),
        Path::new("sessions"),
        &ConfigLayers::new(),
        true,
        None,
    );
    assert_eq!(classify_telemetry(&status).status, CheckStatus::Ok);
    status.telemetry.disabled_reason = None;
    status.telemetry.enabled = true;
    assert_eq!(classify_telemetry(&status).status, CheckStatus::Ok);
    status.telemetry.last_error = Some("export failed".into());
    assert_eq!(classify_telemetry(&status).status, CheckStatus::Warn);
}

#[tokio::test]
async fn check_order_and_count() {
    let w = Workspace::new();
    let checks = collect_checks(&w.agent, &w.cwd).await;
    assert_eq!(
        checks.iter().map(|check| check.name).collect::<Vec<_>>(),
        [
            "version",
            "terminal",
            "settings.global",
            "settings.project",
            "models",
            "auth",
            "session_dir",
            "disk",
            "sandbox",
            "crashes",
            "logging",
            "updates",
            "telemetry",
            "work_protocol_fixture",
        ]
    );
}
