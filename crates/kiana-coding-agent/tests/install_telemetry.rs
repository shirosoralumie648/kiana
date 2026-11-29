mod ops_support;

use std::fs;

use kiana_coding_agent::install_telemetry::STAMP;
use ops_support::{Workspace, code, run};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn start(workspace: &Workspace, base: Option<String>, offline: Option<&str>) {
    let mut command = workspace.command();
    command.args(["--mode", "rpc", "--no-session"]);
    command.env("KIANA_PACKAGE_DIR", &workspace.cwd);
    command.env_remove("KIANA_OFFLINE");
    if let Some(base) = base {
        command.env("KIANA_API_BASE_URL", base);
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
async fn triggers_without_changelog() {
    let workspace = Workspace::new();
    let mock = service(200, 1).await;
    start(&workspace, Some(mock.uri()), None).await;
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
    let mock = service(200, 1).await;
    start(&workspace, Some(mock.uri()), None).await;
    start(&workspace, Some(mock.uri()), None).await;
    mock.verify().await;
}

#[tokio::test]
async fn disabled_env_and_flag() {
    let mock = service(200, 0).await;
    for (base, offline, settings) in [
        (
            Some(mock.uri()),
            None,
            r#"{"enableInstallTelemetry":false}"#,
        ),
        (Some(mock.uri()), Some("0"), "{}"),
        (None, None, "{}"),
    ] {
        let workspace = Workspace::new();
        fs::write(workspace.agent.join("settings.json"), settings).unwrap();
        start(&workspace, base, offline).await;
        assert!(!workspace.agent.join(STAMP).exists());
    }
    mock.verify().await;
}

#[tokio::test]
async fn failure_is_silent() {
    let workspace = Workspace::new();
    let mock = service(500, 1).await;
    start(&workspace, Some(mock.uri()), None).await;
    assert!(!workspace.agent.join(STAMP).exists());
    mock.verify().await;
}
