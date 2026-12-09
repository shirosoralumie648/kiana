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
    for (status, code, message) in [
        (403, "access_denied", "denied (403)"),
        (410, "expired_token", "expired or was already used (410)"),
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
        assert!(error.contains(message), "{error}");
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
    assert_eq!(result.unwrap_err(), "Invalid device authorization response");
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
        (&["auth", "device-code", "--offline"][..], "offline mode"),
        (
            &["login", "--ephemeral", "--device-code", "--offline"][..],
            "offline mode",
        ),
        (&["login", "--device-code"][..], "requires --ephemeral"),
        (&["auth", "device-code"][..], "requires an HTTPS Worker URL"),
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
                "loopback TCP bind unavailable ({error}). In-memory protocol tests cover the pairing state machine."
            );
            return;
        }
        Err(error) => panic!("create loopback listener: {error}"),
    };
    let server = MockServer::builder().listener(listener).start().await;
    let workspace = Workspace::new();
    for args in [
        &["auth", "device-code"][..],
        &["login", "--ephemeral", "--device-code"],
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
        let output = workspace.run(args, &server.uri()).await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{args:?} {stderr}");
        assert!(stdout.contains(SESSION_ID));
        assert!(stderr.contains("discards its credential"), "{stderr}");
        for secret in [TOKEN, DEVICE_CODE] {
            assert!(!stderr.contains(secret));
            assert!(!stdout.contains(secret));
        }
        workspace.assert_unchanged();
        server.verify().await;
        server.reset().await;
    }
}
