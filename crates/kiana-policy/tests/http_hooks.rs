//! HTTP hook 的行为测试：loopback 允许、SSRF、重定向重新校验、跨源剥离凭据、
//! URL 白名单、header 注入清洗。

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_policy::hooks::{
    HookAuditOutcome, HookAuditRecord, HookAuditSink, HookDecision, HookEvent, HookInput,
    HookRegistry, HookRunner, HookRunnerConfig, HookSource, HooksConfig, HttpHookPolicy,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn http_runner(
    project_root: &Path,
    url: &str,
    headers: Value,
    policy: HttpHookPolicy,
) -> HookRunner {
    let mut config = HookRunnerConfig::new(project_root);
    config.http_policy = policy;
    configured_http_runner(
        config,
        HookSource::User,
        json!({"type": "http", "url": url, "headers": headers, "allowedEnvVars": []}),
    )
}

fn configured_http_runner(config: HookRunnerConfig, source: HookSource, hook: Value) -> HookRunner {
    let mut registry = HookRegistry::new();
    let load = HooksConfig::from_value(&json!({"PreToolUse": [{"hooks": [hook]}]}));
    let diagnostics = registry.add_source(source, load, true);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    HookRunner::new(registry, config).expect("runner builds")
}

fn pre_tool_input(root: &Path) -> HookInput {
    HookInput::new(
        HookEvent::PreToolUse,
        "session-http",
        root.to_string_lossy(),
    )
    .with_tool_call("bash", json!({"command": "ls"}))
}

#[tokio::test]
async fn loopback_http_hook_is_allowed_and_json_output_applies() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/hook"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"systemMessage":"remote says hi","hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"remote policy"}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let runner = http_runner(
        temp.path(),
        &format!("{}/hook", server.uri()),
        json!({ "X-Test": "a\r\nX-Evil: 1" }),
        HttpHookPolicy::default(),
    );
    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();

    assert_eq!(outcome.decision, HookDecision::Deny);
    assert_eq!(outcome.reason.as_deref(), Some("remote policy"));
    assert_eq!(outcome.system_messages, vec!["remote says hi"]);
    assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::Blocked);
    assert_eq!(outcome.runs[0].http_status, Some(200));

    let requests = server.received_requests().await.expect("requests recorded");
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(body["hook_event_name"], "PreToolUse");
    assert_eq!(body["tool_name"], "bash");
    assert_eq!(body["cwd"], temp.path().to_string_lossy().as_ref());
    // CRLF 注入被清洗，不能多出 X-Evil header。
    assert_eq!(
        requests[0]
            .headers
            .get("x-test")
            .and_then(|value| value.to_str().ok()),
        Some("aX-Evil: 1")
    );
    assert!(requests[0].headers.get("x-evil").is_none());
}

#[tokio::test]
async fn cross_origin_redirect_strips_all_configured_headers() {
    let temp = TempDir::new().unwrap();
    let target = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/target"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("{}", "application/json"))
        .mount(&target)
        .await;

    let origin = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/start"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", format!("{}/target", target.uri())),
        )
        .mount(&origin)
        .await;

    let runner = http_runner(
        temp.path(),
        &format!("{}/start", origin.uri()),
        json!({
            "Authorization": "Bearer secret",
            "Cookie": "session=abc",
            "X-Keep": "yes"
        }),
        HttpHookPolicy::default(),
    );
    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();
    assert_eq!(outcome.decision, HookDecision::Passthrough);
    assert_eq!(outcome.runs[0].http_status, Some(200));
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("stripped configured headers")),
        "{:?}",
        outcome.warnings
    );

    let origin_requests = origin.received_requests().await.expect("origin requests");
    assert_eq!(origin_requests.len(), 1);
    assert_eq!(
        origin_requests[0]
            .headers
            .get("authorization")
            .and_then(|value| value.to_str().ok()),
        Some("Bearer secret")
    );

    let target_requests = target.received_requests().await.expect("target requests");
    assert_eq!(target_requests.len(), 1);
    assert_eq!(target_requests[0].method.as_str(), "GET");
    assert!(target_requests[0].headers.get("authorization").is_none());
    assert!(target_requests[0].headers.get("cookie").is_none());
    assert!(
        target_requests[0].headers.get("x-keep").is_none(),
        "自定义 header 也可能携带凭据，跨源重定向必须全部丢弃"
    );
    // Content-Type 不是凭据，GET 跳转后也不再需要；无论如何不能带回原站凭据。
    assert_eq!(
        target_requests[0]
            .headers
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        None
    );
}

#[tokio::test]
async fn redirect_to_cloud_metadata_is_rejected() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/start"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", "http://169.254.169.254/latest/meta-data"),
        )
        .mount(&server)
        .await;

    let runner = http_runner(
        temp.path(),
        &format!("{}/start", server.uri()),
        json!({}),
        HttpHookPolicy::default(),
    );
    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();
    assert_eq!(outcome.decision, HookDecision::Passthrough);
    assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::SpawnError);
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("redirect target rejected")),
        "{:?}",
        outcome.warnings
    );
}

#[tokio::test]
async fn url_allowlist_blocks_non_matching_hosts() {
    let temp = TempDir::new().unwrap();
    let allowed = MockServer::start().await;
    let blocked = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("{}", "application/json"))
        .mount(&allowed)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("{}", "application/json"))
        .mount(&blocked)
        .await;

    let runner = http_runner(
        temp.path(),
        &format!("{}/hook", blocked.uri()),
        json!({}),
        HttpHookPolicy {
            allowed_url_patterns: vec![format!("{}*", allowed.uri())],
            allowed_env_vars: None,
        },
    );
    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("does not match the allowed URL patterns")),
        "{:?}",
        outcome.warnings
    );
    assert_eq!(
        blocked.received_requests().await.expect("requests").len(),
        0
    );
}

#[tokio::test]
async fn non_success_status_is_a_warning_only() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500).set_body_string("nope"))
        .mount(&server)
        .await;

    let runner = http_runner(
        temp.path(),
        &format!("{}/hook", server.uri()),
        json!({}),
        HttpHookPolicy::default(),
    );
    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();
    assert_eq!(outcome.decision, HookDecision::Passthrough);
    assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::Warning);
    assert_eq!(outcome.runs[0].http_status, Some(500));
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("non-success status 500")),
        "{:?}",
        outcome.warnings
    );
}

#[tokio::test]
async fn http_hook_timeout_is_reported_and_does_not_block() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(2))
                .set_body_raw("{}", "application/json"),
        )
        .mount(&server)
        .await;

    let mut registry = HookRegistry::new();
    let load = HooksConfig::from_value(&json!({
        "PreToolUse": [{
            "hooks": [{
                "type": "http",
                "url": format!("{}/hook", server.uri()),
                "timeout": 0.2
            }]
        }]
    }));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    registry.add_source(HookSource::User, load, true);
    let runner = HookRunner::new(registry, HookRunnerConfig::new(temp.path())).unwrap();

    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();
    assert_eq!(outcome.decision, HookDecision::Passthrough);
    assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::Timeout);
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("timed out")),
        "{:?}",
        outcome.warnings
    );
}

#[tokio::test]
async fn plain_text_http_body_is_rejected() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;

    let runner = http_runner(
        temp.path(),
        &format!("{}/hook", server.uri()),
        json!({}),
        HttpHookPolicy::default(),
    );
    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();
    assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::InvalidOutput);
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("must return JSON")),
        "{:?}",
        outcome.warnings
    );
}

#[derive(Default)]
struct AuditRecords(Mutex<Vec<HookAuditRecord>>);

impl HookAuditSink for AuditRecords {
    fn record(&self, record: HookAuditRecord) {
        self.0.lock().unwrap().push(record);
    }
}

#[tokio::test]
async fn http_if_filters_requests_and_once_consumes_only_success() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("echo retry"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("echo ready"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("{}", "application/json"))
        .mount(&server)
        .await;

    let audit = Arc::new(AuditRecords::default());
    let runner = configured_http_runner(
        HookRunnerConfig::new(temp.path()).with_audit(audit.clone()),
        HookSource::User,
        json!({
            "type": "http", "url": server.uri(), "if": "Bash(echo:*)",
            "once": true, "statusMessage": "checking request"
        }),
    );

    for (tool, command, expected) in [
        ("read", "echo ready", None),
        ("bash", "ls", None),
        ("bash", "echo retry", Some(HookAuditOutcome::Warning)),
        ("bash", "echo ready", Some(HookAuditOutcome::Success)),
        ("bash", "echo ready", None),
    ] {
        let input = pre_tool_input(temp.path()).with_tool_call(tool, json!({"command": command}));
        let outcome = runner.run_event(&input).await.unwrap();
        if let Some(expected) = expected {
            let [run] = outcome.runs.as_slice() else {
                panic!("expected one run for {tool} {command}: {outcome:?}");
            };
            assert_eq!(run.outcome, expected);
            assert_eq!(run.status_message.as_deref(), Some("checking request"));
        } else {
            assert!(outcome.runs.is_empty(), "{tool} {command}: {outcome:?}");
        }
    }

    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    let records = audit.0.lock().unwrap();
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .all(|record| { record.status_message.as_deref() == Some("checking request") })
    );
}

#[tokio::test]
async fn invalid_http_filters_and_unsupported_async_prevent_requests() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let url = server.uri();
    let load = HooksConfig::from_value(&json!({
        "PreToolUse": [{"hooks": [
            {"type": "http", "url": url, "if": "Bash(echo"},
            {"type": "http", "url": url, "if": null},
            {"type": "http", "url": url, "iff": "Bash(echo:*)"},
            {"type": "http", "url": url, "async": true}
        ]}]
    }));
    let mut registry = HookRegistry::new();
    let diagnostics = registry.add_source(HookSource::User, load, true);
    assert_eq!(diagnostics.len(), 4, "{diagnostics:?}");
    assert!(registry.is_empty());
    let runner = HookRunner::new(registry, HookRunnerConfig::new(temp.path())).unwrap();
    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();

    assert!(outcome.runs.is_empty());
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn enforcing_http_distinguishes_failures_from_success() {
    let temp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    for (route, response, expected_status, expected_audit, expected_decision) in [
        (
            "/unavailable",
            ResponseTemplate::new(503),
            Some(503),
            HookAuditOutcome::Warning,
            HookDecision::Deny,
        ),
        (
            "/invalid-json",
            ResponseTemplate::new(200).set_body_raw("{", "application/json"),
            Some(200),
            HookAuditOutcome::InvalidOutput,
            HookDecision::Deny,
        ),
        (
            "/invalid-type",
            ResponseTemplate::new(200).set_body_raw(r#"{"continue": "yes"}"#, "application/json"),
            Some(200),
            HookAuditOutcome::InvalidOutput,
            HookDecision::Deny,
        ),
        (
            "/invalid-encoding",
            ResponseTemplate::new(200)
                .set_body_raw(b"{\"systemMessage\":\"\xff\"}".to_vec(), "application/json"),
            Some(200),
            HookAuditOutcome::InvalidOutput,
            HookDecision::Deny,
        ),
        (
            "/timeout",
            ResponseTemplate::new(200).set_delay(Duration::from_secs(2)),
            None,
            HookAuditOutcome::Timeout,
            HookDecision::Deny,
        ),
        (
            "/healthy",
            ResponseTemplate::new(204),
            Some(204),
            HookAuditOutcome::Success,
            HookDecision::Passthrough,
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(response)
            .mount(&server)
            .await;
        let timeout = if expected_audit == HookAuditOutcome::Timeout {
            0.15
        } else {
            3.0
        };
        let runner = configured_http_runner(
            HookRunnerConfig::new(temp.path()),
            HookSource::Managed,
            json!({
                "type": "http", "url": format!("{}{route}", server.uri()),
                "enforcement": "enforcing", "timeout": timeout
            }),
        );
        let outcome = runner
            .run_event(&pre_tool_input(temp.path()))
            .await
            .unwrap();
        assert_eq!(outcome.decision, expected_decision, "{route}: {outcome:?}");
        assert_eq!(outcome.runs[0].outcome, expected_audit, "{route}");
        assert_eq!(outcome.runs[0].http_status, expected_status, "{route}");
    }
}

#[tokio::test]
async fn blocking_http_rejects_a_redirect_without_requesting_the_target() {
    let temp = TempDir::new().unwrap();
    let origin = MockServer::start().await;
    let target = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", target.uri()))
        .mount(&origin)
        .await;

    let runner = configured_http_runner(
        HookRunnerConfig::new(temp.path()),
        HookSource::Policy,
        json!({"type": "http", "url": origin.uri(), "onFailure": "block"}),
    );
    let outcome = runner
        .run_event(&pre_tool_input(temp.path()))
        .await
        .unwrap();
    assert_eq!(outcome.decision, HookDecision::Deny);
    assert_eq!(outcome.runs[0].http_status, Some(302));
    assert!(target.received_requests().await.unwrap().is_empty());
}
