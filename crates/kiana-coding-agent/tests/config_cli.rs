//! 真实 CLI 的配置诊断与帮助文本验收。

use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use kiana_json::{parse, stringify};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn create_workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("workspace");
    fs::create_dir(root.path().join("agent")).expect("agent dir");
    fs::create_dir(root.path().join("project")).expect("project dir");
    root
}

fn write_models(root: &Path, base_url: &str) {
    let mut models = kiana_json::parse(
        r#"{
            "providers": {
                "e2e": {
                    "api": "openai-completions",
                    "apiKey": "e2e-not-a-secret",
                    "models": [
                        {
                            "id": "e2e-model",
                            "name": "E2E Model",
                            "contextWindow": 32000,
                            "maxTokens": 1024,
                            "input": ["text"]
                        },
                        {
                            "id": "e2e-model-b",
                            "name": "E2E Model B",
                            "contextWindow": 32000,
                            "maxTokens": 1024,
                            "input": ["text"]
                        }
                    ]
                }
            }
        }"#,
    )
    .expect("models JSON");
    models["providers"]["e2e"]["baseUrl"] = base_url.into();
    fs::write(
        root.join("agent/models.json"),
        kiana_json::stringify_pretty(&models, 2),
    )
    .expect("write models.json");
}

async fn run_cli(root: &Path, args: &[&str]) -> Output {
    run_cli_with_stdin(root, args, None).await
}

async fn run_cli_with_stdin(root: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    run_cli_with_inputs(root, args, stdin, &[]).await
}

async fn run_cli_with_env(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    run_cli_with_inputs(root, args, None, env).await
}

async fn run_cli_with_inputs(
    root: &Path,
    args: &[&str],
    stdin: Option<&str>,
    env: &[(&str, &str)],
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command
        .args(args)
        .current_dir(root.join("project"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .env(
            "KIANA_PACKAGE_DIR",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
        )
        .env("KIANA_OFFLINE", "1")
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("FORCE_COLOR", "0")
        .env("TERM", "dumb")
        .env("NO_PROXY", "127.0.0.1")
        .envs(env.iter().copied())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut child = command.spawn().expect("spawn kiana");
        if let Some(stdin) = stdin {
            let mut pipe = child.stdin.take().expect("child stdin");
            pipe.write_all(stdin.as_bytes()).await.expect("write stdin");
        }
        child.wait_with_output().await.expect("run kiana")
    })
    .await
    .unwrap_or_else(|_| panic!("kiana {args:?} did not exit within 30s"))
}

async fn assert_config_error(root: &Path, args: &[&str], expected: &str) {
    let output = run_cli(root, args).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
    assert!(output.stdout.is_empty(), "{args:?}: {:?}", output.stdout);
    assert!(stderr.contains(expected), "{args:?}: {stderr}");

    match fs::read_dir(root.join("agent/sessions")) {
        Ok(mut sessions) => assert!(sessions.next().is_none(), "{args:?}: session created"),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => panic!("{args:?}: could not inspect sessions: {error}"),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_config_exits_one() {
    let workspace = create_workspace();
    let root = workspace.path();
    let provider = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => Some(MockServer::builder().listener(listener).start().await),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            eprintln!("skipping the mock provider request count: {error}");
            None
        }
        Err(error) => panic!("bind mock provider: {error}"),
    };
    let base_url = provider
        .as_ref()
        .map(|server| format!("{}/v1", server.uri()))
        .unwrap_or_else(|| "http://127.0.0.1:1/v1".to_string());
    write_models(root, &base_url);

    let nul_proxy = stringify(&json!({"httpProxy": "\0"}));
    let cases: &[(&[&str], &str)] = &[
        (&["--config", "=x"], "Error: invalid --config"),
        (&["--config", "theme"], "Error: invalid --config"),
        (&["--config", "a[]=1"], "Error: invalid --config"),
        (&["--config", "a[x]=1"], "Error: invalid --config"),
        (&["--config", "a[-1]=1"], "Error: invalid --config"),
        (&["--config", "a[2]=1"], "Error: invalid --config"),
        (
            &["--config", "a=1", "--config", "a.b=1"],
            "Error: invalid --config",
        ),
        (
            &["--config-json", "[]"],
            "Error: --config-json must be a JSON object",
        ),
        (
            &["--config-json", &nul_proxy],
            "Error: httpProxy cannot contain a NUL byte",
        ),
        (&["--config-json", "{bad"], "Error: invalid --config-json"),
        (
            &["--settings", "/nonexistent.json"],
            "Error: Settings file not found:",
        ),
        (
            &["--settings", "{bad"],
            "Error: Invalid JSON provided to --settings",
        ),
        (
            &["--settings", "[]"],
            "Error: --settings must be a JSON object",
        ),
        (
            &["--settings", "-"],
            "Error: Invalid JSON provided to --settings",
        ),
        (
            &["--no-config=true"],
            "Error: --no-config does not take a value",
        ),
        (
            &["--no-config=false"],
            "Error: --no-config does not take a value",
        ),
    ];
    for (flags, expected) in cases {
        let mut args = vec![
            "--provider",
            "e2e",
            "--model",
            "e2e-model",
            "--print",
            "probe",
        ];
        args.extend_from_slice(flags);
        assert_config_error(root, &args, expected).await;
    }
    assert_config_error(
        root,
        &["--print", "--settings", "-"],
        "Error: --settings - cannot share stdin with the prompt",
    )
    .await;
    assert_config_error(
        root,
        &["--mode", "rpc", "--settings", "-"],
        "Error: --settings - cannot share stdin with the RPC protocol",
    )
    .await;
    if let Some(provider) = provider {
        assert!(
            provider
                .received_requests()
                .await
                .expect("recorded mock requests")
                .is_empty(),
            "invalid arguments reached the mock provider"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn help_matches_golden() {
    let root = create_workspace();
    let output = run_cli(root.path(), &["--help"]).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout, include_bytes!("golden/help.txt"));
    assert!(output.stderr.is_empty(), "{stderr}");
}

#[tokio::test(flavor = "current_thread")]
async fn startup_applies_custom_ca_and_mtls_settings() {
    let workspace = create_workspace();
    let root = workspace.path();
    fs::write(
        root.join("agent/settings.json"),
        r#"{"http":{"caFile":"missing-ca.pem"}}"#,
    )
    .expect("settings");
    assert_config_error(root, &["--list-models"], "tls_ca_read_failed").await;

    fs::write(
        root.join("agent/settings.json"),
        r#"{"http":{"clientCert":"missing-cert.pem"}}"#,
    )
    .expect("settings");
    assert_config_error(
        root,
        &["--list-models"],
        "http.clientCert and http.clientKey must be provided together",
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn untrusted_project_ca_is_excluded_from_startup() {
    let workspace = create_workspace();
    let root = workspace.path();
    fs::create_dir(root.join("project/.kiana")).expect("project configuration directory");
    fs::write(
        root.join("project/.kiana/settings.json"),
        r#"{"http":{"caFile":"missing-project-ca.pem"}}"#,
    )
    .expect("project settings");

    let denied = run_cli(root, &["--help", "--no-approve"]).await;
    assert_eq!(denied.status.code(), Some(0), "{:?}", denied.stderr);
    assert_config_error(root, &["--help", "--approve"], "tls_ca_read_failed").await;
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, stringify(value)).expect("write JSON fixture");
}

fn model_response(request: &Request, bash: Option<&str>) -> ResponseTemplate {
    let body = parse(std::str::from_utf8(&request.body).unwrap()).unwrap();
    let tool_call =
        bash.filter(|_| body["messages"].as_array().unwrap().last().unwrap()["role"] == "user");
    let (delta, finish_reason) = match tool_call {
        Some(command) => (
            json!({"role": "assistant", "tool_calls": [{
                "index": 0,
                "id": "call_config_e2e",
                "type": "function",
                "function": {"name": "bash", "arguments": stringify(&json!({"command": command}))},
            }]}),
            "tool_calls",
        ),
        None => (json!({"role": "assistant", "content": "ok"}), "stop"),
    };
    let chunk = json!({
        "id": "chatcmpl-config-e2e",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": body["model"],
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11},
    });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {}\n\ndata: [DONE]\n\n", stringify(&chunk)),
        "text/event-stream",
    )
}

async fn mock_workspace(bash: Option<&'static str>) -> (tempfile::TempDir, MockServer) {
    let root = create_workspace();
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |request: &Request| model_response(request, bash))
        .mount(&provider)
        .await;
    write_models(root.path(), &format!("{}/v1", provider.uri()));
    write_json(
        &root.path().join("agent/settings.json"),
        &json!({"defaultProvider": "e2e"}),
    );
    (root, provider)
}

async fn request_bodies(provider: &MockServer) -> Vec<Value> {
    provider
        .received_requests()
        .await
        .expect("recorded requests")
        .iter()
        .map(|request| parse(std::str::from_utf8(&request.body).unwrap()).unwrap())
        .collect()
}

fn assert_success(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("Error:"), "{stderr}");
    assert!(!stderr.contains("Warning:"), "{stderr}");
}

async fn assert_models(provider: &MockServer, expected: &[&str]) {
    let bodies = request_bodies(provider).await;
    let models: Vec<_> = bodies.iter().map(|body| body["model"].as_str()).collect();
    assert_eq!(
        models,
        expected.iter().copied().map(Some).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn profile_sets_model() {
    let (root, provider) = mock_workspace(None).await;
    write_json(
        &root.path().join("agent/settings.json"),
        &json!({"profiles": {
            "ci": {"defaultModel": "e2e-model-b"},
            "fallback": {"defaultModel": "e2e-model"},
        }}),
    );
    let args = ["--profile", "ci", "-p", "probe"];
    assert_success(&run_cli(root.path(), &args).await);
    assert_success(
        &run_cli_with_env(root.path(), &["-p", "probe"], &[("KIANA_PROFILE", "ci")]).await,
    );
    assert_success(&run_cli_with_env(root.path(), &args, &[("KIANA_PROFILE", "fallback")]).await);
    assert_models(&provider, &["e2e-model-b", "e2e-model-b", "e2e-model-b"]).await;
}

/// The saved Luna choice must win over the first, distinct account model.
#[tokio::test(flavor = "current_thread")]
async fn configured_luna_and_thinking_are_sent_after_account_discovery() {
    const FIRST_MODEL: &str = "gpt-6.3-astra";
    const SELECTED_MODEL: &str = "gpt-6-luna";
    assert_ne!(FIRST_MODEL, SELECTED_MODEL);
    let root = create_workspace();
    let provider = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": FIRST_MODEL}, {"id": SELECTED_MODEL}
        ]})))
        .expect(1)
        .mount(&provider)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|request: &Request| model_response(request, None))
        .expect(1)
        .mount(&provider)
        .await;
    write_json(
        &root.path().join("agent/models.json"),
        &json!({"providers": {"openai": {
            "baseUrl": format!("{}/v1", provider.uri()),
            "api": "openai-completions", "apiKey": "fixture-test"
        }}}),
    );
    write_json(
        &root.path().join("agent/settings.json"),
        &json!({"defaultProvider": "openai", "defaultModel": SELECTED_MODEL}),
    );
    let output = run_cli_with_env(
        root.path(),
        &["--thinking", "high", "-p", "probe"],
        &[
            ("KIANA_OFFLINE", "0"),
            ("KIANA_API_BASE_URL", &provider.uri()),
        ],
    )
    .await;
    assert_success(&output);
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
    let requests = provider
        .received_requests()
        .await
        .expect("recorded requests");
    let bodies: Vec<Value> = requests
        .iter()
        .filter(|request| {
            request.method.as_str() == "POST" && request.url.path() == "/v1/chat/completions"
        })
        .map(|request| parse(std::str::from_utf8(&request.body).unwrap()).unwrap())
        .collect();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["model"], SELECTED_MODEL);
    assert_ne!(bodies[0]["model"], FIRST_MODEL);
    assert_eq!(bodies[0]["reasoning_effort"], "high");
}

#[tokio::test(flavor = "current_thread")]
async fn unknown_profile_exits_one() {
    let (root, provider) = mock_workspace(None).await;
    assert_config_error(
        root.path(),
        &["--profile", "nope", "-p", "probe"],
        r#"Error: unknown profile "nope""#,
    )
    .await;
    assert_models(&provider, &[]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn unknown_env_profile() {
    let (root, provider) = mock_workspace(None).await;
    let output =
        run_cli_with_env(root.path(), &["-p", "probe"], &[("KIANA_PROFILE", "nope")]).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("Error:"), "{stderr}");
    let warning = r#"Warning: unknown profile "nope" (from KIANA_PROFILE)"#;
    assert!(stderr.lines().any(|line| line == warning), "{stderr}");
    assert_eq!(
        stderr.matches(r#"unknown profile "nope""#).count(),
        1,
        "{stderr}"
    );
    assert_models(&provider, &["e2e-model"]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn extends_cycle_exits_one() {
    let (root, provider) = mock_workspace(None).await;
    write_json(
        &root.path().join("agent/settings.json"),
        &json!({"profiles": {"a": {"extends": "b"}, "b": {"extends": "a"}}}),
    );
    assert_config_error(
        root.path(),
        &["--profile", "a", "-p", "probe"],
        "Error: profile extends cycle: a -> b -> a",
    )
    .await;
    assert_models(&provider, &[]).await;
}

fn last_config_fingerprint(root: &Path, expected_profile: &str) -> String {
    let log = fs::read_to_string(root.join("agent/logs/kiana.log")).expect("read runtime log");
    let (fingerprint, profile) = log
        .lines()
        .rev()
        .find_map(|line| {
            let (_, metadata) = line.split_once("kiana::config: config_fingerprint=")?;
            metadata.split_once(" profile=")
        })
        .expect("session fingerprint in runtime log");
    assert_eq!(profile, expected_profile);
    assert_eq!(fingerprint.len(), 71);
    assert!(fingerprint.starts_with("sha256:"));
    fingerprint.to_string()
}

#[tokio::test(flavor = "current_thread")]
async fn removing_flags_restores_baseline_fingerprint() {
    let (root, provider) = mock_workspace(None).await;
    let root = root.path();
    write_json(
        &root.join("agent/settings.json"),
        &json!({
            "defaultProvider": "e2e",
            "defaultModel": "e2e-model",
            "profiles": {"ci": {"defaultModel": "e2e-model-b"}},
        }),
    );
    let env = [("KIANA_LOG", "info")];
    let args = ["-p", "probe"];
    assert_success(&run_cli_with_env(root, &args, &env).await);
    let baseline = last_config_fingerprint(root, "-");

    assert_success(
        &run_cli_with_env(
            root,
            &["--profile", "ci", "--config", "theme=dark", "-p", "probe"],
            &env,
        )
        .await,
    );
    assert_ne!(last_config_fingerprint(root, "ci"), baseline);

    assert_success(&run_cli_with_env(root, &args, &env).await);
    assert_eq!(last_config_fingerprint(root, "-"), baseline);
    assert_models(&provider, &["e2e-model", "e2e-model-b", "e2e-model"]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn settings_file_sets_model() {
    let (root, provider) = mock_workspace(None).await;
    write_json(
        &root.path().join("project/model.json"),
        &json!({"defaultModel": "e2e-model-b"}),
    );
    let output = run_cli(root.path(), &["--settings", "model.json", "-p", "probe"]).await;
    assert_success(&output);
    assert_models(&provider, &["e2e-model-b"]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn stdin_settings_set_model() {
    let (root, provider) = mock_workspace(None).await;
    let stdin = stringify(&json!({"defaultModel": "e2e-model-b"}));
    let output = run_cli_with_stdin(
        root.path(),
        &["--settings", "-", "-p", "probe"],
        Some(&stdin),
    )
    .await;
    assert_success(&output);
    assert_models(&provider, &["e2e-model-b"]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn inline_settings_set_model() {
    let (root, provider) = mock_workspace(None).await;
    let inline = stringify(&json!({"defaultModel": "e2e-model-b"}));
    let output = run_cli(root.path(), &["--settings", &inline, "-p", "probe"]).await;
    assert_success(&output);
    assert_models(&provider, &["e2e-model-b"]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn later_settings_wins() {
    let (root, provider) = mock_workspace(None).await;
    for (file, model) in [("first.json", "e2e-model"), ("second.json", "e2e-model-b")] {
        write_json(
            &root.path().join("project").join(file),
            &json!({"defaultModel": model}),
        );
    }
    for (first, second) in [("first.json", "second.json"), ("second.json", "first.json")] {
        let output = run_cli(
            root.path(),
            &["--settings", first, "--settings", second, "-p", "probe"],
        )
        .await;
        assert_success(&output);
    }
    assert_models(&provider, &["e2e-model-b", "e2e-model"]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn source_order_is_argv_order() {
    let (root, provider) = mock_workspace(None).await;
    write_json(
        &root.path().join("project/model.json"),
        &json!({"defaultModel": "e2e-model-b"}),
    );
    let json = stringify(&json!({"defaultModel": "e2e-model"}));
    for flags in [
        vec!["--config-json", &json, "--settings", "model.json"],
        vec!["--settings", "model.json", "--config-json", &json],
        vec![
            "--settings",
            "model.json",
            "--config-json",
            &json,
            "--config",
            "defaultModel=e2e-model-b",
        ],
    ] {
        let mut args = vec!["-p", "probe"];
        args.extend(flags);
        assert_success(&run_cli(root.path(), &args).await);
    }
    assert_models(&provider, &["e2e-model-b", "e2e-model", "e2e-model-b"]).await;
}

fn put_ignored_settings(root: &Path) {
    let settings = json!({
        "defaultProvider": "e2e",
        "defaultModel": "e2e-model-b",
        "httpProxy": "http://127.0.0.1:9",
    });
    let project = root.join("project");
    fs::create_dir(project.join(".kiana")).unwrap();
    for file in [
        root.join("agent/settings.json"),
        project.join(".kiana/settings.json"),
        project.join(".kiana/settings.local.json"),
    ] {
        write_json(&file, &settings);
    }
    write_json(
        &root.join("agent/trust.json"),
        &json!({(project.canonicalize().unwrap().to_string_lossy()): true}),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn no_config_ignores_user_settings() {
    let (root, provider) = mock_workspace(None).await;
    put_ignored_settings(root.path());
    assert_success(&run_cli(root.path(), &["--no-config", "-p", "probe"]).await);
    assert_models(&provider, &["e2e-model"]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn no_config_still_applies_cli() {
    let (root, provider) = mock_workspace(None).await;
    put_ignored_settings(root.path());
    let output = run_cli(
        root.path(),
        &[
            "--no-config",
            "--config",
            "defaultModel=e2e-model-b",
            "-p",
            "probe",
        ],
    )
    .await;
    assert_success(&output);
    assert_models(&provider, &["e2e-model-b"]).await;
}

#[tokio::test(flavor = "current_thread")]
async fn no_config_skips_bootstrap_proxy() {
    let (root, provider) = mock_workspace(Some("printenv HTTP_PROXY")).await;
    put_ignored_settings(root.path());
    let output = run_cli(
        root.path(),
        &[
            "--no-config",
            "--permission-mode",
            "bypass",
            "-p",
            "probe proxy",
        ],
    )
    .await;
    assert_success(&output);

    let bodies = request_bodies(&provider).await;
    assert_eq!(bodies.len(), 2, "expected an actual bash tool result");
    let tool = bodies[1]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(tool["role"], "tool");
    let actual = stringify(&tool["content"]);
    assert!(actual.contains("Command exited with code 1"), "{actual}");
    assert!(!actual.contains("http://127.0.0.1:9"), "{actual}");
}

#[tokio::test(flavor = "current_thread")]
async fn legacy_session_still_resumes() {
    let (root, provider) = mock_workspace(None).await;
    let project = root.path().join("project").canonicalize().unwrap();
    let entries = [
        json!({
            "type": "session",
            "version": 3,
            "id": "legacy-config-e2e",
            "timestamp": "2026-01-01T00:00:00Z",
            "cwd": project.to_string_lossy(),
            "parentSession": "parent.jsonl",
        }),
        json!({
            "type": "message",
            "id": "legacy-config-e2e-u",
            "parentId": null,
            "timestamp": "2026-01-01T00:00:01Z",
            "message": {
                "role": "user",
                "content": [{"type": "text", "text": "retained legacy conversation"}],
                "timestamp": 1,
            },
        }),
        json!({
            "type": "message",
            "id": "legacy-config-e2e-a",
            "parentId": "legacy-config-e2e-u",
            "timestamp": "2026-01-01T00:00:02Z",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "retained legacy reply"}],
                "api": "openai-completions",
                "provider": "e2e",
                "model": "e2e-model",
                "usage": {
                    "input": 1,
                    "output": 2,
                    "cacheRead": 0,
                    "cacheWrite": 0,
                    "totalTokens": 3,
                    "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0},
                },
                "stopReason": "stop",
                "timestamp": 2,
            },
        }),
    ];
    let session = project.join("legacy.jsonl");
    let mut jsonl = String::new();
    for entry in &entries {
        jsonl.push_str(&stringify(entry));
        jsonl.push('\n');
    }
    fs::write(&session, jsonl).unwrap();
    let output = run_cli(
        root.path(),
        &["--session", session.to_str().unwrap(), "-p", "resume"],
    )
    .await;
    assert_success(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("Replayed the interrupted prompt"),
        "{stderr}"
    );
    let bodies = request_bodies(&provider).await;
    assert_eq!(bodies.len(), 1);
    assert!(stringify(&bodies[0]["messages"]).contains("retained legacy conversation"));
    let last_user = bodies[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|message| message["role"] == "user")
        .expect("a user message in the resume request");
    assert_eq!(last_user["content"][0]["text"], "resume");
}

#[tokio::test(flavor = "current_thread")]
async fn configured_models_are_not_reported_as_unverified() {
    let (root, provider) = mock_workspace(None).await;
    let models_d = root.path().join("agent/models.d");
    fs::create_dir(&models_d).expect("models.d");
    write_json(
        &models_d.join("10-local.json"),
        &json!({
            "providers": {
                "e2e": {
                    "models": {
                        "e2e-model-drop-in": {
                            "mode": "define",
                            "api": "openai-completions",
                            "baseUrl": format!("{}/v1", provider.uri()),
                            "contextWindow": 32000,
                            "maxTokens": 1024
                        }
                    }
                }
            }
        }),
    );
    write_json(
        &root.path().join("agent/settings.json"),
        &json!({"defaultProvider": "e2e", "defaultModel": "e2e-model-drop-in"}),
    );

    let plain = run_cli(
        root.path(),
        &["--provider", "e2e", "--model", "e2e-model", "-p", "probe"],
    )
    .await;
    assert_success(&plain);

    let json_output = run_cli(
        root.path(),
        &[
            "--provider",
            "e2e",
            "--model",
            "e2e-model",
            "--output-format",
            "json",
            "-p",
            "probe",
        ],
    )
    .await;
    assert_success(&json_output);

    let drop_in = run_cli(
        root.path(),
        &[
            "--provider",
            "e2e",
            "--model",
            "e2e-model-drop-in",
            "-p",
            "probe",
        ],
    )
    .await;
    assert_success(&drop_in);

    let configured_default = run_cli(root.path(), &["-p", "probe"]).await;
    assert_success(&configured_default);
    let configured_default_stderr = String::from_utf8_lossy(&configured_default.stderr);
    assert!(
        !configured_default_stderr.contains("这个型号没有按你选的强度发"),
        "implicit default thinking level must not warn: {configured_default_stderr}"
    );

    for flag in ["--help", "--version"] {
        let output = run_cli(
            root.path(),
            &["--provider", "e2e", "--model", "e2e-model", flag],
        )
        .await;
        assert_eq!(output.status.code(), Some(0), "{flag}: {:?}", output.stderr);
        assert!(output.stderr.is_empty(), "{flag}: {:?}", output.stderr);
    }

    let unsupported_thinking = run_cli(
        root.path(),
        &[
            "--provider",
            "e2e",
            "--model",
            "e2e-model",
            "--thinking",
            "high",
            "-p",
            "probe",
        ],
    )
    .await;
    assert_eq!(unsupported_thinking.status.code(), Some(0));
    let thinking_stderr = String::from_utf8_lossy(&unsupported_thinking.stderr);
    assert!(
        thinking_stderr.contains("这个型号没有按你选的强度发"),
        "{thinking_stderr}"
    );
    assert!(
        !thinking_stderr.contains("没能核对这个型号"),
        "{thinking_stderr}"
    );

    let unknown = run_cli(
        root.path(),
        &[
            "--provider",
            "e2e",
            "--model",
            "not-in-models-json",
            "-p",
            "probe",
        ],
    )
    .await;
    assert_eq!(unknown.status.code(), Some(0), "{:?}", unknown.stderr);
    let unknown_stderr = String::from_utf8_lossy(&unknown.stderr);
    assert_eq!(
        unknown_stderr.matches("没能核对这个型号").count(),
        1,
        "{unknown_stderr}"
    );

    for flag in ["--help", "--version"] {
        let output = run_cli(
            root.path(),
            &["--provider", "e2e", "--model", "not-in-models-json", flag],
        )
        .await;
        assert_eq!(output.status.code(), Some(0), "{flag}: {:?}", output.stderr);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("没能核对这个型号"), "{flag}: {stderr}");
    }

    assert_models(
        &provider,
        &[
            "e2e-model",
            "e2e-model",
            "e2e-model-drop-in",
            "e2e-model-drop-in",
            "e2e-model",
            "not-in-models-json",
        ],
    )
    .await;
}
