//! Exercise auth commands in separate processes with an isolated agent directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use kiana_coding_agent::cli::auth_status::ALL_AUTH_ERROR_CODES;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const KEY: &str = "sk-fixture-key";
const CORRUPT_DOCUMENTS: &[&str] = &[r#"{"anthropic":"#, "[]", r#""x""#, ""];

struct Workspace {
    root: TempDir,
}

impl Workspace {
    fn new(mode: &str) -> Self {
        let workspace = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for directory in ["agent", "project", "bin", "keyring"] {
            fs::create_dir(workspace.root.path().join(directory)).unwrap();
        }
        workspace.set_mode(mode);
        workspace
    }

    fn set_mode(&self, mode: &str) {
        self.write_json(
            "agent/settings.json",
            &json!({
                "defaultProvider": "anthropic",
                "credentials": { "store": mode },
            }),
        );
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn write_json(&self, name: &str, value: &Value) {
        fs::write(self.path(name), kiana_json::stringify(value)).unwrap();
    }

    #[cfg(target_os = "linux")]
    fn install_keyring(&self) {
        use std::os::unix::fs::PermissionsExt;

        let command = self.path("bin/secret-tool");
        fs::write(
            &command,
            r#"#!/bin/sh
payload="$KIANA_TEST_KEYRING_DIR/payload"
case "$1" in
  lookup) if [ -f "$payload" ]; then /bin/cat "$payload"; else exit 1; fi ;;
  store) /bin/cat > "$payload" ;;
  clear) /bin/rm -f "$payload" ;;
  *) exit 2 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(command, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
        command
            .args(args)
            .current_dir(self.path("project"))
            .env_clear()
            .env("PATH", self.path("bin"))
            .env("HOME", self.root.path())
            .env("KIANA_CODING_AGENT_DIR", self.path("agent"))
            .env("KIANA_TEST_KEYRING_DIR", self.path("keyring"))
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_OFFLINE", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    async fn run(&self, args: &[&str]) -> Output {
        tokio::time::timeout(Duration::from_secs(20), self.command(args).output())
            .await
            .expect("command timed out")
            .expect("run kiana")
    }

    async fn login(&self, args: &[&str], key: &str) -> Output {
        // Authentication must probe a real listing. Never contact a real provider.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        self.write_json(
            "agent/models.json",
            &json!({"providers":{
                "anthropic":{"baseUrl":endpoint,"api":"anthropic-messages"},
                "openai":{"baseUrl":endpoint,"api":"openai-responses"},
                "google":{"baseUrl":endpoint,"api":"google-generative-ai"}
            }}),
        );
        let request = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = [0; 8192];
            let size = stream.read(&mut data).await.unwrap();
            let headers = String::from_utf8_lossy(&data[..size]);
            let (status, body) = if headers.contains("sk-reject") {
                ("401 Unauthorized", "sk-reject")
            } else if headers.contains("/v1beta/models") {
                ("200 OK", r#"{"models":[{"name":"models/fixture"}]}"#)
            } else {
                ("200 OK", r#"{"data":[{"id":"fixture"}]}"#)
            };
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 {status}
Content-Length: {}
Connection: close

{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let mut child = self
            .command(&["auth", "login", "--api-key-stdin"])
            .env_remove("KIANA_OFFLINE")
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("KIANA_TELEMETRY", "0")
            .args(args)
            .stdin(Stdio::piped())
            .spawn()
            .expect("start kiana");
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(key.as_bytes()).await.expect("write key");
        drop(stdin);
        let result = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
            .await
            .expect("login timed out")
            .expect("wait for kiana");
        request.abort();
        fs::remove_file(self.path("agent/models.json")).unwrap();
        result
    }

    async fn status(&self, code: i32) -> String {
        let output = self.run(&["auth", "status", "--json"]).await;
        assert_code(&output, code);
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(stdout.lines().count(), 1, "{stdout:?}");
        assert_secret_free(&stdout);
        stdout.trim_end().to_owned()
    }

    fn auth_path(&self) -> PathBuf {
        self.path("agent/auth.json")
    }

    #[cfg(target_os = "linux")]
    fn keyring_contents(&self) -> String {
        fs::read_to_string(self.path("keyring/payload")).unwrap()
    }
}

fn assert_code(output: &Output, code: i32) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_secret_free(output: &str) {
    let secrets = regex::Regex::new(r"(?i)sk-|[a-z0-9_-]{24,}").unwrap();
    assert!(!secrets.is_match(output), "{output:?}");
}

fn api_key(key: &str) -> Value {
    json!({ "type": "api_key", "key": key })
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn status_json_reports_logged_in_and_method() {
    let workspace = Workspace::new("auto");
    workspace.install_keyring();

    insta::assert_snapshot!("status_logged_out", workspace.status(1).await);
    assert_code(&workspace.login(&[], KEY).await, 0);
    insta::assert_snapshot!("status_logged_in", workspace.status(0).await);

    fs::remove_file(workspace.path("bin/secret-tool")).unwrap();
    workspace.write_json(
        "agent/settings.json",
        &json!({"defaultProvider": "openai", "credentials":{"store":"auto"}}),
    );
    workspace.write_json(
        "agent/auth.json",
        &json!({
            "openai": {
                "type": "oauth",
                "clientId": "fixture-user-app",
                "issuer": "https://auth.openai.com",
                "subject": "fixture-user",
                "scopes": ["chatgpt.tokens.use.direct"],
                "expiresAt": 9_999_999_999_999_u64,
                "access": "sk-oauth-fixture",
                "refresh": "fixture-oauth-refresh",
                "expires": 9_999_999_999_999_u64,
                "email": "example@example.org",
                "orgId": "org-123",
                "orgName": "Example Org",
                "subscriptionType": "pro",
            }
        }),
    );
    insta::assert_snapshot!("status_full", workspace.status(0).await);
    let mut creds =
        serde_json::from_slice::<Value>(&fs::read(workspace.auth_path()).unwrap()).unwrap();
    creds["openai"]["orgName"] = json!("long-opaque-value-that-must-be-hidden");
    creds["openai"]["subscriptionType"] = json!("fixture-oauth-refresh");
    workspace.write_json("agent/auth.json", &creds);
    let redacted = kiana_json::parse(&workspace.status(0).await).unwrap();
    assert!(redacted.get("orgName").is_none());
    assert!(redacted.get("subscriptionType").is_none());

    creds["openai"]["expires"] = json!(1);
    creds["openai"]["expiresAt"] = json!(1);
    workspace.write_json("agent/auth.json", &creds);
    let unchanged = fs::read(workspace.auth_path()).unwrap();
    let expired = kiana_json::parse(&workspace.status(1).await).unwrap();
    assert_eq!(expired["loginMethod"], "用 ChatGPT 登录 · 已过期");
    assert_eq!(expired["expiresAt"], 1);
    assert!(expired.get("error").is_none());
    assert_eq!(unchanged, fs::read(workspace.auth_path()).unwrap());
}

#[tokio::test]
async fn status_json_exit_codes() {
    let workspace = Workspace::new("file");
    assert_eq!(
        kiana_json::parse(&workspace.status(1).await).unwrap()["loggedIn"],
        false
    );
    workspace.write_json(
        "agent/settings.json",
        &json!({
            "defaultProvider": "anthropic",
            "env": {"ANTHROPIC_API_KEY": "sk-configured-key"},
        }),
    );
    let ambient = kiana_json::parse(&workspace.status(0).await).unwrap();
    assert_eq!(ambient["apiKeySource"], "ANTHROPIC_API_KEY");
    workspace.write_json("agent/auth.json", &json!({"anthropic": api_key(KEY)}));
    let stored = kiana_json::parse(&workspace.status(0).await).unwrap();
    assert_eq!(stored["apiKeySource"], "stored credential");

    workspace.write_json("agent/auth.json", &json!({"openai": api_key(KEY)}));
    let output = workspace
        .run(&["auth", "status", "--model", "openai/gpt-4o", "--json"])
        .await;
    assert_code(&output, 0);
    let status = serde_json::from_slice::<Value>(&output.stdout).unwrap();
    assert_eq!(status["loggedIn"], true);
    assert_eq!(status["apiProvider"], "openai");
    assert_eq!(status["authMethod"], "api_key");
}

#[tokio::test]
async fn status_distinguishes_cloud_local_browser_and_key_methods() {
    let workspace = Workspace::new("file");
    for (id, method, code) in [
        ("amazon-bedrock", "使用 AWS 凭证 · 已检测到", 0),
        ("openai", "用 ChatGPT 登录", 1),
        ("openrouter", "浏览器授权", 1),
        ("ollama", "无需登录", 0),
        ("anthropic", "使用 API 密钥", 1),
    ] {
        let mut command = workspace.command(&["auth", "status", "--provider", id, "--json"]);
        let output = command
            .env("AWS_PROFILE", "fixture-profile")
            .output()
            .await
            .unwrap();
        assert_code(&output, code);
        let status = serde_json::from_slice::<Value>(&output.stdout).unwrap();
        assert_eq!(status["loginMethod"], method, "{id}: {status}");
        assert_eq!(status["loggedIn"], code == 0);
        assert!(!status.to_string().contains("fixture-profile"));
    }
}

#[tokio::test]
async fn replacing_a_first_party_endpoint_disables_its_old_authorization() {
    let workspace = Workspace::new("file");
    workspace.write_json("agent/auth.json", &json!({
        "openrouter":{"type":"oauth","access":KEY,"refresh":"","expires":9_007_199_254_740_991_i64}
    }));
    let args = ["auth", "status", "--provider", "openrouter", "--json"];
    assert_code(&workspace.run(&args).await, 0);
    workspace.write_json(
        "agent/models.json",
        &json!({"providers":{
            "openrouter":{"baseUrl":"http://127.0.0.1:1/v1","api":"openai-completions"}
        }}),
    );
    let output = workspace.run(&args).await;
    assert_code(&output, 1);
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status["loginMethod"], "使用 API 密钥");
    let text = workspace
        .run(&["auth", "status", "--provider", "openrouter", "--text"])
        .await;
    assert!(!String::from_utf8_lossy(&text.stdout).contains("openrouter.ai"));
}

#[tokio::test]
async fn status_text_human_readable() {
    let workspace = Workspace::new("file");
    let output = workspace.run(&["auth", "status", "--text"]).await;
    assert_code(&output, 1);
    assert_eq!(
        output.stdout,
        "provider: anthropic\nauth: none\nstore: file\nlogin: 使用 API 密钥\nhttps://platform.claude.com/settings/keys\n".as_bytes()
    );
    workspace.write_json("agent/auth.json", &json!({"anthropic": api_key(KEY)}));
    let output = workspace.run(&["auth", "status", "--text"]).await;
    assert_code(&output, 0);
    assert_eq!(
        output.stdout,
        "provider: anthropic\nauth: api_key\nstore: file\nlogin: 使用 API 密钥 · 已配置\n"
            .as_bytes()
    );
}

#[tokio::test]
async fn status_reports_keyring_unavailable() {
    let workspace = Workspace::new("keyring");
    let output = workspace.run(&["auth", "status", "--text"]).await;
    assert_code(&output, 1);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("provider: anthropic\nauth: none\nstore: keyring (unavailable: "));
    assert_eq!(stdout.lines().count(), 5);
    assert!(!stdout.contains('\x1b'));
    let status = kiana_json::parse(&workspace.status(1).await).unwrap();
    assert_eq!(status["error"]["code"], "keyring_unavailable");
    assert_eq!(status["loggedIn"], false);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn login_api_key_persists_to_keyring_without_plaintext() {
    let workspace = Workspace::new("auto");
    workspace.install_keyring();
    let output = workspace
        .login(&["--provider", "anthropic"], " \tsk-fixture-key\r\n")
        .await;
    assert_code(&output, 0);
    assert_eq!(output.stdout, b"Logged in to anthropic\n");
    assert!(!workspace.auth_path().exists());
    let payload = kiana_json::parse(&workspace.keyring_contents()).unwrap();
    assert_eq!(payload["anthropic"], api_key(KEY));
    assert_eq!(
        kiana_json::parse(&workspace.status(0).await).unwrap()["credentialStore"],
        "keyring"
    );
}

#[tokio::test]
async fn retired_subscription_key_is_rejected_before_discovery() {
    let workspace = Workspace::new("file");
    // The fixture would accept this value if it reached the model endpoint.
    let output = workspace.login(&[], "sk-ant-oat-retired").await;
    assert_code(&output, 1);
    assert!(!stderr(&output).contains("sk-ant-oat"));
    assert!(!workspace.auth_path().exists());
}

#[tokio::test]
async fn rejected_login_keeps_existing_credentials_and_hides_body() {
    let workspace = Workspace::new("file");
    for existing in [false, true] {
        if existing {
            assert_code(&workspace.login(&[], KEY).await, 0);
        }
        let previous = fs::read(workspace.auth_path()).ok();
        let output = workspace.login(&[], "sk-reject").await;
        assert_code(&output, 1);
        assert!(stderr(&output).contains("401"));
        assert!(!stderr(&output).contains("sk-reject"));
        assert_eq!(previous, fs::read(workspace.auth_path()).ok());
    }
}

#[tokio::test]
async fn login_requires_nonempty_key() {
    let workspace = Workspace::new("file");
    for input in ["", " \t\r\n"] {
        let output = workspace.login(&[], input).await;
        assert_code(&output, 1);
        assert!(stderr(&output).contains("api key is empty"));
        assert!(!workspace.auth_path().exists());
    }
    let output = workspace.login(&[], "first\nsecond").await;
    assert_code(&output, 1);
    assert!(stderr(&output).contains("invalid_api_key"));
    assert!(!workspace.auth_path().exists());
}

#[tokio::test]
async fn login_unknown_provider_exits_two() {
    let workspace = Workspace::new("file");
    let output = workspace.login(&["--provider", "bogus"], KEY).await;
    assert_code(&output, 2);
    let stderr = stderr(&output);
    assert!(stderr.contains("unknown_provider"));
    assert!(stderr.contains("Available providers:"));
    assert!(stderr.contains("anthropic") && stderr.contains("openai"));
    assert!(!workspace.auth_path().exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn login_again_overwrites_previous_credential() {
    let workspace = Workspace::new("auto");
    workspace.install_keyring();
    assert_code(&workspace.login(&[], KEY).await, 0);
    assert_code(
        &workspace.login(&["--provider", "openai"], "sk-other").await,
        0,
    );
    assert_code(&workspace.login(&[], "sk-new").await, 0);
    let payload = workspace.keyring_contents();
    assert_eq!(
        payload,
        r#"{"anthropic":{"type":"api_key","key":"sk-new"},"openai":{"type":"api_key","key":"sk-other"}}"#
    );
}

#[tokio::test]
async fn device_authorization_is_discoverable_from_auth_and_headless_login() {
    let workspace = Workspace::new("file");
    let help = workspace.run(&["auth", "--help"]).await;
    assert_code(&help, 0);
    let text = String::from_utf8(help.stdout).unwrap();
    for entry in [
        "kiana auth device-code",
        "kiana login --device-code",
        "SSH",
        "用 ChatGPT 登录",
        "openrouter",
        "AWS 凭证",
    ] {
        assert!(text.contains(entry), "missing {entry}");
    }
    let login = workspace
        .command(&["auth", "login"])
        .env("SSH_TTY", "/dev/test")
        .output()
        .await
        .unwrap();
    assert_code(&login, 1);
    assert!(stderr(&login).contains("kiana login --device-code"));
    assert!(!workspace.auth_path().exists());
}

#[tokio::test]
async fn login_without_tty_and_stdin_flag_fails_fast() {
    let workspace = Workspace::new("file");
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        workspace.command(&["auth", "login"]).output(),
    )
    .await
    .expect("noninteractive login must fail fast")
    .expect("run kiana");
    assert_code(&output, 1);
    assert!(stderr(&output).contains("no tty: pass --api-key-stdin"));
    assert!(output.stdout.is_empty());
    assert!(!workspace.auth_path().exists());
}

#[tokio::test]
async fn login_retired_subscription_methods_exit_two() {
    let workspace = Workspace::new("file");
    let output = workspace
        .run(&["auth", "login", "--console", "--claudeai"])
        .await;
    assert_code(&output, 2);
    assert_eq!(
        stderr(&output),
        "Anthropic requires an API key. Use kiana auth login --provider anthropic --api-key-stdin\n"
    );
    assert!(!workspace.auth_path().exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn logout_removes_credential_from_keyring() {
    for mode in ["keyring", "auto"] {
        let workspace = Workspace::new(mode);
        workspace.install_keyring();
        for provider in ["anthropic", "openai", "google"] {
            assert_code(&workspace.login(&["--provider", provider], KEY).await, 0);
        }
        workspace.write_json("agent/auth.json", &json!({
            "anthropic": api_key("sk-old"), "openai": api_key("sk-legacy"), "google": api_key("sk-kept")
        }));
        let output = workspace.run(&["auth", "logout"]).await;
        assert_code(&output, 0);
        assert_eq!(output.stdout, b"Logged out of anthropic\n");
        assert_eq!(
            kiana_json::parse(&workspace.status(1).await).unwrap()["loggedIn"],
            false
        );
        let keyring = kiana_json::parse(&workspace.keyring_contents()).unwrap();
        assert_eq!(
            keyring.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["openai", "google"]
        );
        assert_code(
            &workspace
                .run(&["auth", "logout", "--provider", "openai"])
                .await,
            0,
        );
        let file = kiana_json::parse(&fs::read_to_string(workspace.auth_path()).unwrap()).unwrap();
        assert_eq!(file, json!({"google": api_key("sk-kept")}));
        assert_eq!(
            kiana_json::parse(&workspace.keyring_contents()).unwrap(),
            json!({"google": api_key(KEY)})
        );
        assert_code(&workspace.run(&["auth", "logout", "google"]).await, 0);
        assert!(!workspace.path("keyring/payload").exists());
    }
}

#[tokio::test]
async fn logout_unknown_provider_exits_two() {
    let workspace = Workspace::new("file");
    assert_code(&workspace.run(&["auth", "logout", "bogus"]).await, 2);
    assert!(!workspace.auth_path().exists());
}

#[tokio::test]
async fn logout_with_keyring_unavailable_fails_loudly() {
    let workspace = Workspace::new("keyring");
    workspace.write_json("agent/auth.json", &json!({"anthropic": api_key(KEY)}));
    let original = fs::read(workspace.auth_path()).unwrap();
    let output = workspace.run(&["auth", "logout"]).await;
    assert_code(&output, 1);
    assert!(stderr(&output).contains("keyring_unavailable"));
    assert_eq!(fs::read(workspace.auth_path()).unwrap(), original);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn auto_logout_falls_back_to_plaintext_when_the_system_keyring_is_unavailable() {
    let workspace = Workspace::new("auto");
    workspace.write_json(
        "agent/auth.json",
        &json!({"anthropic": api_key(KEY), "google": api_key("kept")}),
    );
    let output = workspace.run(&["auth", "logout"]).await;
    assert_code(&output, 0);
    let file = kiana_json::parse(&fs::read_to_string(workspace.auth_path()).unwrap()).unwrap();
    assert_eq!(file, json!({"google": api_key("kept")}));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn auto_logout_preserves_plaintext_when_the_system_keyring_times_out() {
    use std::os::unix::fs::PermissionsExt;

    let workspace = Workspace::new("auto");
    let command = workspace.path("bin/secret-tool");
    fs::write(&command, "#!/bin/sh\nexec /bin/sleep 15\n").unwrap();
    fs::set_permissions(command, fs::Permissions::from_mode(0o700)).unwrap();
    workspace.write_json("agent/auth.json", &json!({"anthropic": api_key(KEY)}));
    let original = fs::read(workspace.auth_path()).unwrap();

    let output = workspace.run(&["auth", "logout"]).await;
    assert_code(&output, 1);
    assert!(stderr(&output).contains("keyring_timeout"));
    assert_eq!(fs::read(workspace.auth_path()).unwrap(), original);
}

#[tokio::test]
async fn logout_when_logged_out_is_noop() {
    for mode in ["file", "ephemeral"] {
        let workspace = Workspace::new(mode);
        let output = workspace.run(&["auth", "logout"]).await;
        assert_code(&output, 0);
        assert_eq!(output.stdout, b"Not logged in\n");
        assert!(!workspace.auth_path().exists());
    }
}

#[tokio::test]
async fn status_on_legacy_plaintext_matches_old_auth_check() {
    let workspace = Workspace::new("file");
    fs::remove_file(workspace.path("agent/settings.json")).unwrap();
    workspace.write_json("agent/auth.json", &json!({"anthropic": api_key(KEY)}));
    let old = workspace
        .run(&["auth", "check", "--provider", "anthropic", "--json"])
        .await;
    assert_code(&old, 0);
    let old = serde_json::from_slice::<Value>(&old.stdout).unwrap();
    let status = kiana_json::parse(&workspace.status(0).await).unwrap();
    assert_eq!(status["loggedIn"], old["status"] == "ready");
    assert_eq!(status["authMethod"], old["authType"]);
    assert_eq!(status["apiKeySource"], "stored credential");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn rollback_to_file_still_logged_in() {
    let workspace = Workspace::new("keyring");
    workspace.install_keyring();
    assert_code(&workspace.login(&[], KEY).await, 0);
    assert!(!workspace.auth_path().exists());
    workspace.set_mode("file");
    let status = kiana_json::parse(&workspace.status(0).await).unwrap();
    assert_eq!(status["credentialStore"], "file");
    assert!(workspace.auth_path().exists());

    let logout_before_restore = Workspace::new("keyring");
    logout_before_restore.install_keyring();
    assert_code(&logout_before_restore.login(&[], KEY).await, 0);
    logout_before_restore.set_mode("file");
    assert_code(&logout_before_restore.run(&["auth", "logout"]).await, 0);
    assert!(!logout_before_restore.auth_path().exists());
    assert!(!logout_before_restore.path("keyring/payload").exists());
    assert!(
        !logout_before_restore
            .path("agent/auth.json.keyring")
            .exists()
    );
}

#[test]
fn error_codes_are_stable() {
    const EXPECTED: [&str; 15] = [
        "keyring_unavailable",
        "keyring_locked",
        "keyring_timeout",
        "keyring_verify_failed",
        "keyring_backend_error",
        "invalid_api_key",
        "unknown_provider",
        "empty_api_key",
        "auth_json_invalid",
        "auth_json_unreadable",
        "tls_ca_read_failed",
        "tls_ca_parse_failed",
        "tls_client_cert_read_failed",
        "tls_client_key_read_failed",
        "tls_client_key_encrypted",
    ];
    assert_eq!(ALL_AUTH_ERROR_CODES, EXPECTED);
    insta::assert_snapshot!("error_codes", ALL_AUTH_ERROR_CODES.join("\n"));
}

#[test]
fn error_codes_documented() {
    let documentation = include_str!("../../../docs/wiki/user/cli.md");
    for code in ALL_AUTH_ERROR_CODES {
        assert!(
            documentation.contains(&format!("| `{code}` |")),
            "missing error code {code}"
        );
    }
}

async fn assert_bad_status(workspace: &Workspace, code: &str) {
    let output = workspace.run(&["auth", "status", "--json"]).await;
    assert_code(&output, 1);
    let stdout = String::from_utf8(output.stdout.clone()).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    let status = serde_json::from_slice::<Value>(&output.stdout).unwrap();
    assert_eq!(status["loggedIn"], false);
    assert_eq!(status["error"]["code"], code);
    let stderr = stderr(&output);
    assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
    assert!(stderr.starts_with("Warning: ") && stderr.contains(code));
}

#[tokio::test]
async fn status_with_corrupt_auth_json_fails_without_panic() {
    let workspace = Workspace::new("file");
    for bad in CORRUPT_DOCUMENTS {
        fs::write(workspace.auth_path(), bad).unwrap();
        assert_bad_status(&workspace, "auth_json_invalid").await;
    }
    fs::remove_file(workspace.auth_path()).unwrap();
    fs::create_dir(workspace.auth_path()).unwrap();
    assert_bad_status(&workspace, "auth_json_unreadable").await;
    let output = workspace.run(&["auth", "logout"]).await;
    assert_code(&output, 1);
    assert!(stderr(&output).contains("auth_json_unreadable"));
    for mode in ["file", "auto"] {
        workspace.set_mode(mode);
        let output = workspace.run(&["-p", "probe"]).await;
        assert_code(&output, 1);
        assert!(stderr(&output).contains("auth_json_unreadable"));
    }
    assert!(workspace.auth_path().is_dir());
}

#[tokio::test]
async fn logout_with_corrupt_auth_json_is_explicit() {
    let workspace = Workspace::new("keyring");
    #[cfg(target_os = "linux")]
    {
        workspace.install_keyring();
        assert_code(&workspace.login(&[], KEY).await, 0);
    }
    for bad in CORRUPT_DOCUMENTS {
        fs::write(workspace.auth_path(), bad).unwrap();
        let output = workspace.run(&["auth", "logout"]).await;
        assert_code(&output, 1);
        assert!(stderr(&output).contains("auth_json_invalid"));
        #[cfg(target_os = "linux")]
        assert!(workspace.keyring_contents().contains(KEY));
    }
}

#[tokio::test]
async fn corrupt_auth_json_is_not_autorepaired() {
    let workspace = Workspace::new("file");
    for mode in ["file", "auto", "keyring"] {
        workspace.set_mode(mode);
        for bad in CORRUPT_DOCUMENTS {
            fs::write(workspace.auth_path(), bad).unwrap();
            assert_bad_status(&workspace, "auth_json_invalid").await;
            assert_code(&workspace.run(&["auth", "logout"]).await, 1);
            #[cfg(target_os = "linux")]
            workspace.install_keyring();
            let output = workspace.run(&["-p", "/permissions"]).await;
            if mode == "keyring" {
                assert!(!stderr(&output).contains("auth_json_invalid"), "{output:?}");
            } else {
                assert_code(&output, 1);
                assert!(stderr(&output).contains("auth_json_invalid"), "{output:?}");
            }
            assert_eq!(fs::read(workspace.auth_path()).unwrap(), bad.as_bytes());
            let files = fs::read_dir(workspace.path("agent"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name());
            assert_eq!(
                files
                    .filter(|name| name.to_string_lossy().starts_with("auth.json"))
                    .count(),
                1
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn auth_json_permission_denied_is_reported() {
    use std::os::unix::fs::PermissionsExt;

    let workspace = Workspace::new("file");
    workspace.write_json("agent/auth.json", &json!({"anthropic": api_key(KEY)}));
    let path = workspace.auth_path();
    let before = fs::read(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    // A privileged test user can read mode 000; the directory case still covers read errors.
    if fs::read(&path).is_err() {
        assert_bad_status(&workspace, "auth_json_unreadable").await;
        let output = workspace.run(&["auth", "logout"]).await;
        assert_code(&output, 1);
        assert!(stderr(&output).contains("Permission denied"));
        for mode in ["file", "auto"] {
            workspace.set_mode(mode);
            let output = workspace.run(&["-p", "probe"]).await;
            assert_code(&output, 1);
            assert!(stderr(&output).contains("auth_json_unreadable"));
        }
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0);
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
}
