//! Exercise Worker pairing and its local persistence boundary.

use std::cell::RefCell;
use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::Path;
use std::process::Output as ProcessOutput;
use std::time::Duration;

use kiana_ai::auth::types::{AuthOperationOptions, Credential};
use kiana_coding_agent::Output;
use kiana_coding_agent::device_auth_cli::{
    DEVICE_AUTH_PROVIDER, DeviceAuthResponse, with_device_session,
};
use kiana_json::js_object::stringify;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::time::{Instant, timeout};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const START: &str = "/api/auth/device/start";
const POLL: &str = "/api/auth/device/poll";
const DEVICE_CODE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const SESSION_ID: &str = "12345678-1234-1234-1234-123456789abc";
const TOKEN: &str =
    "kds1.12345678-1234-1234-1234-123456789abc.BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

fn start() -> Value {
    json!({
        "device_code": DEVICE_CODE,
        "user_code": "KIAN-123456",
        "verification_uri": "https://example.invalid/pair?flow=device",
        "verification_uri_complete": "https://example.invalid/pair?flow=device&user_code=KIAN-123456",
        "expires_in": 180,
        "interval": 1
    })
}

fn grant(token: &str) -> Value {
    json!({
        "access_token": token,
        "token_type": "Bearer",
        "session_id": SESSION_ID,
        "expires_in": 120,
        "max_quota_usd": 0.5,
        "memory_scopes": ["Project"],
        "project_ids": ["fixture-project"],
        "remote_control": "none"
    })
}

fn reply(status: u16, retry_after: Option<u64>, body: Value) -> DeviceAuthResponse {
    DeviceAuthResponse::new(status, retry_after, stringify(&body).into_bytes())
}

#[tokio::test(start_paused = true)]
async fn polls_pending_with_exponential_backoff_and_stores_the_single_claim_until_drop() {
    let output = Output::capture();
    let started = Instant::now();
    let attempts = RefCell::new(Vec::new());
    let store = with_device_session(
        &output,
        async |route, body| {
            if route == START {
                assert_eq!(body.as_ref(), b"{}");
                return Ok(reply(200, None, start()));
            }
            assert_eq!(route, POLL);
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"device_code": DEVICE_CODE})
            );
            let mut attempts = attempts.borrow_mut();
            attempts.push(started.elapsed());
            match attempts.len() {
                1 => Ok(reply(202, None, json!({"error": "authorization_pending"}))),
                2 => Ok(reply(
                    429,
                    Some(11),
                    json!({"error": "slow_down", "interval": 11}),
                )),
                3 => Ok(reply(200, None, grant(TOKEN))),
                _ => panic!("a successful claim must stop polling"),
            }
        },
        async |store| {
            let value = store
                .read(DEVICE_AUTH_PROVIDER, AuthOperationOptions::default())
                .await
                .unwrap();
            let Some(Credential::OAuth(value)) = value else {
                panic!("expected the in-memory Worker bearer")
            };
            assert_eq!(value.access, TOKEN);
            assert!(value.refresh.is_empty());
            store
        },
    )
    .await
    .unwrap();
    assert_eq!(attempts.into_inner(), [1, 3, 14].map(Duration::from_secs));
    assert!(
        store
            .read(DEVICE_AUTH_PROVIDER, AuthOperationOptions::default())
            .await
            .unwrap()
            .is_none()
    );
    let stdout = output.captured_stdout();
    assert!(
        stdout.contains("flow=device&user_code=KIAN-123456"),
        "{stdout}"
    );
    assert!(stdout.contains(SESSION_ID), "{stdout}");
    assert!(!stdout.contains(TOKEN));
    assert!(!stdout.contains(DEVICE_CODE));
}

#[tokio::test(start_paused = true)]
async fn pending_then_denied_or_expired_ends_without_consuming_a_credential() {
    for (status, code, kind) in [
        (403, "access_denied", "forbidden"),
        (410, "expired_token", "session_expired"),
    ] {
        let output = Output::capture();
        let poll_count = std::cell::Cell::new(0);
        let error = with_device_session(
            &output,
            async |route, _| {
                if route == START {
                    return Ok(reply(200, None, start()));
                }
                poll_count.set(poll_count.get() + 1);
                if poll_count.get() == 1 {
                    return Ok(reply(202, None, json!({"error": "authorization_pending"})));
                }
                Ok(reply(status, None, json!({"error": code})))
            },
            async |_| panic!("denial and expiry cannot install a credential"),
        )
        .await
        .unwrap_err();
        assert_eq!(poll_count.get(), 2);
        assert_eq!(error.kind(), kind);
        assert!(!output.captured_stdout().contains("authorized"));
    }
}

#[tokio::test(start_paused = true)]
async fn rejects_a_bearer_bound_to_a_different_session_without_exposing_it() {
    let output = Output::capture();
    let mismatched = TOKEN.replace(SESSION_ID, "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    let result = with_device_session(
        &output,
        async |route, _| {
            if route == START {
                Ok(reply(200, None, start()))
            } else {
                Ok(reply(200, None, grant(&mismatched)))
            }
        },
        async |_| panic!("an unbound token must never be installed"),
    )
    .await;
    assert_eq!(result.unwrap_err().kind(), "invalid_device_auth_response");
    assert!(!output.captured_stdout().contains(&mismatched));
}

struct Workspace(tempfile::TempDir);

impl Workspace {
    fn new() -> Self {
        let workspace = tempfile::tempdir().unwrap();
        for name in ["home", "agent", "project"] {
            fs::create_dir(workspace.path().join(name)).unwrap();
        }
        fs::write(workspace.path().join("agent/auth.json"), b"{}\n").unwrap();
        Self(workspace)
    }

    async fn run(&self, args: &[&str], base: &str) -> ProcessOutput {
        self.run_with_lang(args, base, Some("zh")).await
    }

    async fn run_with_lang(&self, args: &[&str], base: &str, lang: Option<&str>) -> ProcessOutput {
        self.run_with_environment(args, base, "KIANA_LANG", lang)
            .await
    }

    async fn run_with_environment(
        &self,
        args: &[&str],
        base: &str,
        key: &str,
        lang: Option<&str>,
    ) -> ProcessOutput {
        let home = self.0.path().join("home");
        let agent = self.0.path().join("agent");
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
        command
            .args(args)
            .current_dir(self.0.path().join("project"))
            .env_clear()
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", &home)
            .env("LOCALAPPDATA", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("KIANA_AGENT_DIR", &agent)
            .env("KIANA_CODING_AGENT_DIR", &agent)
            .env("KIANA_API_BASE_URL", base)
            .env("KIANA_LOG", "trace")
            .env("KIANA_TELEMETRY", "1")
            .kill_on_drop(true);
        if let Some(lang) = lang {
            command.env(key, lang);
        }
        timeout(Duration::from_secs(10), command.output())
            .await
            .unwrap()
            .unwrap()
    }

    fn assert_unchanged(&self) {
        let base = self.0.path();
        assert!(empty(&base.join("home")));
        assert!(empty(&base.join("project")));
        let entries: Vec<_> = fs::read_dir(base.join("agent"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, ["auth.json"]);
        assert_eq!(fs::read(base.join("agent/auth.json")).unwrap(), b"{}\n");
    }
}

fn empty(directory: &Path) -> bool {
    fs::read_dir(directory).unwrap().next().is_none()
}

const ACCOUNT_ID: &str = "a388609f-025c-44aa-a763-8a9b90efbaa1";
const EXPIRES_AT_MS: u64 = 4_102_444_800_000;

fn write_device_session(workspace: &Workspace, origin: &str) {
    let path = workspace.0.path().join("agent/device-session.json");
    let record = json!({
        "origin": origin,
        "accountId": ACCOUNT_ID,
        "deviceId": SESSION_ID,
        "expiresAtMs": EXPIRES_AT_MS,
        "token": format!("kds1.{SESSION_ID}.{}", "C".repeat(43)),
    });
    fs::write(&path, stringify(&record)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[tokio::test]
async fn cli_error_boundaries_show_distinct_next_steps_in_both_languages() {
    let workspace = Workspace::new();
    let output = workspace
        .run(
            &["login", "--device-code", "--offline"],
            "https://example.invalid",
        )
        .await;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("离线模式下已禁用云端连接"), "{stderr}");
    assert!(stderr.contains("关闭离线模式后重试。"), "{stderr}");

    let output = workspace
        .run(&["devices", "list"], "https://example.invalid")
        .await;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("请先运行 kiana login --device-code。"),
        "{stderr}"
    );
    assert!(
        stderr.contains("运行 kiana login --device-code 登录。"),
        "{stderr}"
    );

    let expired = MockServer::start().await;
    let workspace = Workspace::new();
    write_device_session(&workspace, &expired.uri());
    Mock::given(method("GET"))
        .and(path("/api/devices"))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&expired)
        .await;
    let output = workspace.run(&["devices", "list"], &expired.uri()).await;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("设备登录已过期或被吊销"), "{stderr}");
    assert!(
        stderr.contains("重新运行 kiana login --device-code。"),
        "{stderr}"
    );

    let failing = MockServer::start().await;
    let workspace = Workspace::new();
    write_device_session(&workspace, &failing.uri());
    Mock::given(method("GET"))
        .and(path("/api/devices"))
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&failing)
        .await;
    let output = workspace.run(&["devices", "list"], &failing.uri()).await;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("云端请求失败（HTTP 500）"), "{stderr}");
    assert!(
        stderr.contains("服务端出错，请稍后重试；反复失败请检查服务地址。"),
        "{stderr}"
    );

    let english = MockServer::start().await;
    let workspace = Workspace::new();
    write_device_session(&workspace, &english.uri());
    Mock::given(method("GET"))
        .and(path("/api/devices"))
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&english)
        .await;
    let output = workspace
        .run_with_lang(&["devices", "list"], &english.uri(), Some("en"))
        .await;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Cloud request failed (HTTP 500)"),
        "{stderr}"
    );
    assert!(
        stderr.contains("The service failed. Try again later"),
        "{stderr}"
    );
}

#[tokio::test]
async fn unconfigured_account_login_explains_three_setup_paths_without_writes() {
    if [
        option_env!("KIANA_DEFAULT_CLOUD_ORIGIN"),
        option_env!("KIANA_CLOUD_ORIGIN"),
    ]
    .into_iter()
    .flatten()
    .any(|v| !v.is_empty())
    {
        return;
    }
    let workspace = Workspace::new();
    for args in [&["login"][..], &["login", "--device-code"][..]] {
        let output = workspace.run(args, "").await;
        assert!(!output.status.success());
        let message = String::from_utf8_lossy(&output.stderr);
        for hint in [
            "KIANA_API_BASE_URL",
            "kiana cloud deploy",
            "npx wrangler login",
            "只在本机",
            "kiana auth login",
        ] {
            assert!(message.contains(hint), "{args:?} {message}");
        }
    }
    workspace.assert_unchanged();
}

#[tokio::test]
async fn cloud_deploy_refuses_ephemeral_and_no_config_before_any_network() {
    let workspace = Workspace::new();
    for (args, reason) in [
        (&["--ephemeral", "cloud", "deploy"][..], "--ephemeral"),
        (&["--no-config", "cloud", "deploy"][..], "--no-config"),
    ] {
        let output = workspace.run(args, "http://127.0.0.1:1").await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} {stderr}");
        assert!(stderr.contains(reason), "{args:?} {stderr}");
    }
    let output = workspace
        .run(
            &["--ephemeral", "cloud", "deploy", "--help"],
            "http://127.0.0.1:1",
        )
        .await;
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Usage: kiana cloud deploy"));
    workspace.assert_unchanged();
}

#[tokio::test]
async fn cloud_dispatch_reaches_cloud_cli_without_double_slicing() {
    let workspace = Workspace::new();

    let help = workspace
        .run(&["cloud", "--help"], "http://127.0.0.1:1")
        .await;
    assert!(help.status.success());
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("Usage: kiana cloud deploy"),
        "{}",
        String::from_utf8_lossy(&help.stderr)
    );

    let bare = workspace.run(&["cloud"], "http://127.0.0.1:1").await;
    let stderr = String::from_utf8_lossy(&bare.stderr);
    assert!(!bare.status.success());
    assert!(stderr.contains("缺少子命令"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");

    let unknown = workspace
        .run(&["cloud", "deploy", "--bogus"], "http://127.0.0.1:1")
        .await;
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(!unknown.status.success());
    assert!(stderr.contains("未知参数：--bogus"), "{stderr}");

    for args in [
        &["--offline", "cloud", "deploy"][..],
        &["--offline", "cloud", "deploy", "--name", "foo"][..],
    ] {
        let output = workspace.run(args, "http://127.0.0.1:1").await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} {stderr}");
        assert!(!stderr.contains("缺少子命令"), "{args:?} {stderr}");
        assert!(stderr.contains("无法下载"), "{args:?} {stderr}");
        assert!(
            stderr.contains("network self-update is unavailable offline"),
            "{args:?} {stderr}"
        );
    }
    workspace.assert_unchanged();
}

#[tokio::test]
async fn cli_forms_show_help_and_fail_closed_offline_or_on_invalid_endpoint_without_writes() {
    let workspace = Workspace::new();
    let endpoint = "http://example.invalid";
    for args in [
        &["auth", "device-code", "--help"][..],
        &["login", "--ephemeral", "--device-code", "--help"],
    ] {
        let output = workspace.run(args, endpoint).await;
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("Usage: kiana auth device-code"));
    }
    for (args, reason) in [
        (
            &["auth", "device-code", "--offline"][..],
            "离线模式下已禁用云端连接",
        ),
        (
            &["login", "--ephemeral", "--device-code", "--offline"][..],
            "离线模式下已禁用云端连接",
        ),
        (
            &["login", "--device-code"][..],
            "设备授权需要 HTTPS Worker 地址或本机回环 HTTP 地址",
        ),
        (
            &["auth", "device-code"][..],
            "设备授权需要 HTTPS Worker 地址或本机回环 HTTP 地址",
        ),
    ] {
        let output = workspace.run(args, endpoint).await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(reason), "{args:?} {stderr}");
    }
    workspace.assert_unchanged();
}

#[tokio::test]
async fn cli_pairs_over_loopback_without_printing_or_persisting_secrets() {
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            eprintln!(
                "skipping: loopback TCP is unavailable ({error}). In-memory protocol tests cover the pairing state machine."
            );
            return;
        }
        Err(error) => panic!("create loopback listener: {error}"),
    };
    let server = MockServer::builder().listener(listener).start().await;
    let workspace = Workspace::new();
    for (args, language, approval, authorized, discarded) in [
        (
            &["auth", "device-code"][..],
            "en",
            "Approve this temporary device",
            "Temporary device session authorized",
            "discards its credential",
        ),
        (
            &["login", "--ephemeral", "--device-code"],
            "zh",
            "请在浏览器确认临时设备",
            "临时设备会话已授权",
            "丢弃其凭据",
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(START))
            .and(body_json(json!({})))
            .respond_with(ResponseTemplate::new(200).set_body_string(stringify(&start())))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(POLL))
            .and(body_json(json!({"device_code": DEVICE_CODE})))
            .respond_with(ResponseTemplate::new(200).set_body_string(stringify(&grant(TOKEN))))
            .expect(1)
            .mount(&server)
            .await;
        let output = workspace
            .run_with_lang(args, &server.uri(), Some(language))
            .await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{args:?} {stderr}");
        assert!(stdout.contains(SESSION_ID));
        assert!(stdout.contains(approval), "{stdout}");
        assert!(stdout.contains(authorized), "{stdout}");
        assert!(stderr.contains(discarded), "{stderr}");
        for secret in [TOKEN, DEVICE_CODE] {
            assert!(!stderr.contains(secret));
            assert!(!stdout.contains(secret));
        }
        workspace.assert_unchanged();
        server.verify().await;
        server.reset().await;
    }
}

#[tokio::test]
async fn persistent_pairing_follows_system_language() {
    for (language, expected, absent) in [
        (
            "en_US.UTF-8",
            [
                "Device pairing code:",
                "Confirm the device name and code",
                "Device registered",
            ],
            "设备已登记",
        ),
        (
            "zh_CN.UTF-8",
            [
                "设备配对码：",
                "请在浏览器确认设备名称和验证码",
                "设备已登记",
            ],
            "Device pairing code:",
        ),
        (
            "C",
            [
                "Device pairing code:",
                "Confirm the device name and code",
                "Device registered",
            ],
            "设备已登记",
        ),
    ] {
        let server = MockServer::start().await;
        let workspace = Workspace::new();
        Mock::given(method("POST"))
            .and(path(START))
            .respond_with(ResponseTemplate::new(200).set_body_string(stringify(&start())))
            .expect(1)
            .mount(&server)
            .await;
        let mut token = grant(TOKEN);
        token["account_id"] = json!(ACCOUNT_ID);
        Mock::given(method("POST"))
            .and(path(POLL))
            .respond_with(ResponseTemplate::new(200).set_body_string(stringify(&token)))
            .expect(1)
            .mount(&server)
            .await;
        let output = workspace
            .run_with_environment(
                &["login", "--device-code", "--name", "test"],
                &server.uri(),
                "LANG",
                Some(language),
            )
            .await;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        for phrase in expected {
            assert!(text.contains(phrase), "{language}: {text}");
        }
        assert!(!text.contains(absent), "{language}: {text}");
        assert!(text.contains(&format!("{}/pair?user_code=KIAN-123456", server.uri())));
        assert!(!text.contains(TOKEN));
        assert!(!text.contains(DEVICE_CODE));
    }
}

#[tokio::test]
async fn persistent_device_logs_in_connects_only_to_issuer_and_can_be_revoked() {
    let server = MockServer::start().await;
    let workspace = Workspace::new();
    Mock::given(method("POST"))
        .and(path(START))
        .and(body_json(
            json!({"persistent":true,"os":std::env::consts::OS,"name":"笔记本"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_string(stringify(&start())))
        .expect(1)
        .mount(&server)
        .await;
    let mut token = grant(TOKEN);
    token["account_id"] = json!("a388609f-025c-44aa-a763-8a9b90efbaa1");
    Mock::given(method("POST"))
        .and(path(POLL))
        .respond_with(ResponseTemplate::new(200).set_body_string(stringify(&token)))
        .expect(1)
        .mount(&server)
        .await;
    let credentials = workspace.0.path().join("agent/device-session.json");
    let result = workspace
        .run(
            &["login", "--device-code", "--name", "笔记本"],
            &server.uri(),
        )
        .await;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(credentials.is_file());
    let message = String::from_utf8(result.stdout).unwrap();
    assert!(message.contains(&format!("{}/pair?user_code=KIAN-123456", server.uri())));
    assert!(!message.contains("example.invalid"));
    for secret in [TOKEN, DEVICE_CODE] {
        assert!(!message.contains(secret));
        assert!(!String::from_utf8_lossy(&result.stderr).contains(secret));
    }
    let inspect = workspace
        .run(
            &["connect", "--dry-run", "--json"],
            "https://different.invalid",
        )
        .await;
    let plan: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(plan["device_id"], SESSION_ID);
    assert_eq!(
        plan["endpoint"],
        format!("{}/api/mesh/relay", server.uri().replace("http:", "ws:"))
    );
    assert!(!String::from_utf8_lossy(&inspect.stdout).contains(TOKEN));
    let manual = workspace
        .run(
            &[
                "connect",
                "--relay",
                "wss://different.invalid",
                "--device-id",
                SESSION_ID,
            ],
            &server.uri(),
        )
        .await;
    assert!(!manual.status.success());
    assert!(String::from_utf8_lossy(&manual.stderr).contains("no device credential"));
    Mock::given(method("DELETE"))
        .and(path(format!("/api/devices/{SESSION_ID}")))
        .and(wiremock::matchers::header(
            "authorization",
            format!("Bearer {TOKEN}"),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let result = workspace
        .run(&["devices", "logout"], "https://different.invalid")
        .await;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!credentials.exists());
    server.verify().await;
    workspace.assert_unchanged();
}
