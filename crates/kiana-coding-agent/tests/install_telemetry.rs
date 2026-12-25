use crate::ops_support;

use std::fs;

use kiana_coding_agent::install_telemetry::STAMP;
use ops_support::{Workspace, code, run};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn start(
    workspace: &Workspace,
    base: Option<String>,
    telemetry: Option<&str>,
    offline: Option<&str>,
) {
    let mut command = workspace.command();
    command.args(["--mode", "rpc", "--no-session"]);
    command.env("KIANA_PACKAGE_DIR", &workspace.cwd);
    command.env_remove("KIANA_OFFLINE");
    if let Some(base) = base {
        command.env("KIANA_API_BASE_URL", base);
    }
    if let Some(telemetry) = telemetry {
        command.env("KIANA_TELEMETRY", telemetry);
    }
    if let Some(offline) = offline {
        command.env("KIANA_OFFLINE", offline);
    }
    let result = tokio::task::spawn_blocking(move || run(&mut command))
        .await
        .unwrap();
    code(&result, 0);
}

async fn service(status: u16, calls: u64) -> MockServer {
    let mock = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/report-install"))
        .and(query_param("version", kiana_core::config::VERSION))
        .respond_with(ResponseTemplate::new(status))
        .expect(calls)
        .mount(&mock)
        .await;
    mock
}

#[tokio::test]
async fn env_opt_in_triggers_without_changelog_or_settings() {
    let workspace = Workspace::new();
    let mock = service(200, 1).await;
    start(&workspace, Some(mock.uri()), Some("1"), None).await;
    assert_eq!(
        fs::read_to_string(workspace.agent.join(STAMP)).unwrap(),
        kiana_core::config::VERSION
    );
    assert!(!workspace.cwd.join("CHANGELOG.md").exists());
    mock.verify().await;
}

#[tokio::test]
async fn second_start_is_silent() {
    let workspace = Workspace::new();
    fs::write(
        workspace.agent.join("settings.json"),
        r#"{"enableInstallTelemetry":true}"#,
    )
    .unwrap();
    let mock = service(200, 1).await;
    start(&workspace, Some(mock.uri()), None, None).await;
    start(&workspace, Some(mock.uri()), None, None).await;
    mock.verify().await;
}

#[tokio::test]
async fn default_config_is_silent() {
    let workspace = Workspace::new();
    let mock = service(200, 0).await;
    start(&workspace, Some(mock.uri()), None, None).await;
    assert!(!workspace.agent.join(STAMP).exists());
    mock.verify().await;
}

#[tokio::test]
async fn env_opt_out_overrides_enabled_settings() {
    let workspace = Workspace::new();
    fs::write(
        workspace.agent.join("settings.json"),
        r#"{"enableInstallTelemetry":true}"#,
    )
    .unwrap();
    let mock = service(200, 0).await;
    start(&workspace, Some(mock.uri()), Some("0"), None).await;
    assert!(!workspace.agent.join(STAMP).exists());
    mock.verify().await;
}

#[tokio::test]
async fn offline_or_missing_endpoint_prevents_reporting() {
    let mock = service(200, 0).await;
    for (base, offline) in [(Some(mock.uri()), Some("0")), (None, None)] {
        let workspace = Workspace::new();
        start(&workspace, base, Some("1"), offline).await;
        assert!(!workspace.agent.join(STAMP).exists());
    }
    mock.verify().await;
}

#[tokio::test]
async fn runtime_explains_install_policy_without_exposing_the_service_address() {
    let mock = service(200, 1).await;
    for (endpoint, offline, switch, expected) in [
        (true, None, "on", "allowed"),
        (true, Some("0"), "on", "offline"),
        (false, None, "on", "no_endpoint"),
        (true, None, "0", "disabled"),
    ] {
        let workspace = Workspace::new();
        let mut command = workspace.command();
        command
            .args(["--app", "agent", "-p", "/status --runtime --json"])
            .env_remove("KIANA_OFFLINE")
            .env("KIANA_TELEMETRY", switch)
            .env("KIANA_SKIP_VERSION_CHECK", "1");
        if endpoint {
            command.env("KIANA_API_BASE_URL", mock.uri());
        }
        if let Some(offline) = offline {
            command.env("KIANA_OFFLINE", offline);
        }
        let result = tokio::task::spawn_blocking(move || run(&mut command))
            .await
            .unwrap();
        code(&result, 0);
        let output = String::from_utf8(result.stdout).unwrap();
        assert!(!output.contains(&mock.uri()));
        let status = kiana_json::parse(&output).unwrap();
        assert_eq!(status["telemetry"]["installReportPolicy"], expected);
        assert_eq!(status["telemetry"]["attributionEnabled"], switch == "on");
        assert_eq!(workspace.agent.join(STAMP).exists(), expected == "allowed");
    }
    mock.verify().await;
}

#[tokio::test]
async fn embedded_offline_skips_report_without_mutating_environment() {
    const CHILD: &str = "KIANA_TEST_EMBEDDED_OFFLINE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let code = tokio::task::LocalSet::new()
            .run_until(async {
                let code = kiana_coding_agent::main(
                    ["--offline", "--mode", "rpc", "--no-session"]
                        .map(String::from)
                        .into(),
                    None,
                )
                .await;
                kiana_coding_agent::Output::process().flush().await;
                code
            })
            .await;
        assert_eq!(code, 0);
        assert!(std::env::var_os("KIANA_OFFLINE").is_none());
        assert!(std::env::var_os("KIANA_SKIP_VERSION_CHECK").is_none());
        assert!(!kiana_core::config::offline_override_enabled());
        return;
    }

    // Set up an isolated embedding process without modifying the test runner's environment.
    let workspace = Workspace::new();
    let mock = service(200, 0).await;
    let template = workspace.command();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .env_clear()
        .envs(
            template
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .env_remove("KIANA_OFFLINE")
        .env_remove("KIANA_SKIP_VERSION_CHECK")
        .env("KIANA_PACKAGE_DIR", &workspace.cwd)
        .env("KIANA_API_BASE_URL", mock.uri())
        .env("KIANA_TELEMETRY", "1")
        .env(CHILD, "1")
        .current_dir(&workspace.cwd)
        .stdin(std::process::Stdio::null())
        .args([
            "--exact",
            test_name!("embedded_offline_skips_report_without_mutating_environment"),
        ]);
    let result = tokio::task::spawn_blocking(move || run(&mut command))
        .await
        .unwrap();
    code(&result, 0);
    assert!(!workspace.agent.join(STAMP).exists());
    mock.verify().await;
}

#[tokio::test]
async fn failure_is_silent() {
    let workspace = Workspace::new();
    let mock = service(500, 1).await;
    start(&workspace, Some(mock.uri()), Some("1"), None).await;
    assert!(!workspace.agent.join(STAMP).exists());
    mock.verify().await;
}

#[tokio::test]
async fn legacy_service_receives_at_most_three_failed_install_reports() {
    let workspace = Workspace::new();
    // The legacy fixture only implements the install endpoint. Its default 404
    // on discovery must leave legacy reporting enabled within the retry cap.
    let mock = service(500, 3).await;
    for _ in 0..4 {
        start(&workspace, Some(mock.uri()), Some("1"), None).await;
    }
    assert!(!workspace.agent.join(STAMP).exists());
    mock.verify().await;
}
