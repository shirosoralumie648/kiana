use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_config::McpGovernancePaths;
use kiana_config::auth::storage::FileAuthStorageBackend;
use kiana_extensions::builtins::mcp::cli::{
    McpCommandOptions, run_mcp_command_with_governance_paths,
};
use kiana_extensions::builtins::mcp::oauth::{
    LoginOAuthOverrides, McpOAuthCredentialStore, McpOAuthSettings, apply_login_oauth_overrides,
};
use serde_json::{Value, json};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const OVERRIDES: LoginOAuthOverrides<'_> = LoginOAuthOverrides {
    scope: Some("new:read new:write"),
    callback_url: Some("http://localhost:9876/new-callback"),
    auth_server_metadata_url: Some("https://new.example/.well-known/oauth-authorization-server"),
};

#[test]
fn applies_all_oauth_flags_to_default_settings() {
    let settings = apply_login_oauth_overrides(McpOAuthSettings::default(), &OVERRIDES).unwrap();
    assert_eq!(
        settings,
        McpOAuthSettings {
            scope: OVERRIDES.scope.map(str::to_owned),
            callback_url: OVERRIDES.callback_url.map(str::to_owned),
            auth_server_metadata_url: OVERRIDES
                .auth_server_metadata_url
                .map(|url| Url::parse(url).unwrap()),
            ..McpOAuthSettings::default()
        }
    );
}

#[test]
fn replaces_configured_values_and_preserves_unspecified_settings() {
    let base = McpOAuthSettings {
        scope: Some("old:read".to_owned()),
        callback_url: Some("http://127.0.0.1:4444/callback".to_owned()),
        auth_server_metadata_url: Some(Url::parse("https://old.example/metadata").unwrap()),
        callback_port: Some(4444),
        client_id: Some("configured-client".to_owned()),
        client_secret: Some("configured-secret".to_owned()),
        client_name: Some("configured-name".to_owned()),
        ..McpOAuthSettings::default()
    };
    let settings = apply_login_oauth_overrides(base.clone(), &OVERRIDES).unwrap();
    assert_eq!(
        settings,
        McpOAuthSettings {
            scope: OVERRIDES.scope.map(str::to_owned),
            callback_url: OVERRIDES.callback_url.map(str::to_owned),
            auth_server_metadata_url: OVERRIDES
                .auth_server_metadata_url
                .map(|url| Url::parse(url).unwrap()),
            ..base.clone()
        }
    );

    let scope_only = LoginOAuthOverrides {
        scope: OVERRIDES.scope,
        ..LoginOAuthOverrides::default()
    };
    assert_eq!(
        apply_login_oauth_overrides(base.clone(), &scope_only).unwrap(),
        McpOAuthSettings {
            scope: OVERRIDES.scope.map(str::to_owned),
            ..base
        }
    );
}

struct Fixture {
    _root: tempfile::TempDir,
    cwd: PathBuf,
    agent_dir: PathBuf,
    user_config: String,
    local_config: String,
}

struct CliResult {
    status: i32,
    stdout: String,
    stderr: String,
    opened_urls: Vec<String>,
}

impl Fixture {
    fn new(server: Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("workspace");
        let agent_dir = root.path().join("agent");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&agent_dir).unwrap();
        let local_key = cwd.canonicalize().unwrap().to_str().unwrap().to_owned();
        let user_config = config_bytes(&json!({
            "mcpServers": {"remote": {"url": "https://user.example/mcp"}}
        }));
        let local_config = config_bytes(&json!({
            (local_key): {"mcpServers": {"remote": server}}
        }));
        fs::write(agent_dir.join("mcp.json"), &user_config).unwrap();
        fs::write(agent_dir.join("mcp.local.json"), &local_config).unwrap();
        Self {
            _root: root,
            cwd,
            agent_dir,
            user_config,
            local_config,
        }
    }

    fn assert_configs_unchanged(&self) {
        for (name, expected) in [
            ("mcp.json", &self.user_config),
            ("mcp.local.json", &self.local_config),
        ] {
            assert_eq!(
                fs::read(self.agent_dir.join(name)).unwrap(),
                expected.as_bytes(),
                "{name}"
            );
        }
    }

    fn assert_no_login_side_effects(&self) {
        self.assert_configs_unchanged();
        let mut files: Vec<_> = fs::read_dir(&self.agent_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        files.sort();
        assert_eq!(files, ["mcp.json", "mcp.local.json"]);
    }

    async fn run(&self, args: &[&str]) -> CliResult {
        let stdout = Arc::new(Mutex::new(Vec::new()));
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let opened_urls = Arc::new(Mutex::new(Vec::new()));
        let record = |lines: &Arc<Mutex<Vec<String>>>| {
            let lines = Arc::clone(lines);
            Arc::new(move |line: &str| lines.lock().unwrap().push(line.to_owned()))
        };
        let auth_path = self.agent_dir.join("mcp-auth.json");
        let credentials = McpOAuthCredentialStore::new(
            Some(FileAuthStorageBackend::new(&auth_path.to_string_lossy()).into()),
            Some(self.agent_dir.clone()),
        );
        let status = run_mcp_command_with_governance_paths(
            args.iter().map(|arg| (*arg).to_owned()).collect(),
            McpCommandOptions {
                cwd: self.cwd.clone(),
                agent_dir: self.agent_dir.clone(),
                credentials: Some(Arc::new(credentials)),
                open_url: Some(record(&opened_urls)),
                log: Some(record(&stdout)),
                error: Some(record(&stderr)),
            },
            &McpGovernancePaths {
                user_settings: self.agent_dir.join("settings.json"),
                system_dir: self.agent_dir.join("system"),
                managed_settings: self.agent_dir.join("managed-settings.json"),
                enterprise_settings: self.agent_dir.join("enterprise-settings.json"),
            },
        )
        .await;
        CliResult {
            status,
            stdout: stdout.lock().unwrap().join("\n"),
            stderr: stderr.lock().unwrap().join("\n"),
            opened_urls: opened_urls.lock().unwrap().clone(),
        }
    }
}

fn config_bytes(value: &Value) -> String {
    // A write through the config serializer would change these bytes.
    format!("  {}\n\n", kiana_json::stringify(value))
}

fn unused_server(cwd_marker: &Path) -> Value {
    json!({
        "url": "http://127.0.0.1:1/mcp",
        "headers": {
            "X-Test-Connection": format!("!touch '{}' && printf connected", cwd_marker.display())
        },
    })
}

#[tokio::test]
async fn invalid_flags_fail_before_connecting_or_writing() {
    let marker_dir = tempfile::tempdir().unwrap();
    let marker = marker_dir.path().join("connected");
    let fixture = Fixture::new(unused_server(&marker));
    let cases: &[(&[&str], &str)] = &[
        (
            &["--oauth-callback-url", "javascript:alert(1)"],
            "--oauth-callback-url must be a valid HTTP or HTTPS URL",
        ),
        (
            &["--oauth-callback-url="],
            "--oauth-callback-url must be a valid HTTP or HTTPS URL",
        ),
        (
            &["--oauth-callback-url=http:///localhost"],
            "--oauth-callback-url must be a valid HTTP or HTTPS URL",
        ),
        (
            &["--oauth-auth-server-metadata-url=javascript:alert(1)"],
            "--oauth-auth-server-metadata-url must be a valid HTTP or HTTPS URL",
        ),
        (
            &["--oauth-auth-server-metadata-url", ""],
            "--oauth-auth-server-metadata-url must be a valid HTTP or HTTPS URL",
        ),
        (
            &["--oauth-auth-server-metadata-url", "https://[broken"],
            "--oauth-auth-server-metadata-url must be a valid HTTP or HTTPS URL",
        ),
        (
            &["--oauth-auth-server-metadata-url=http://metadata.example/"],
            "--oauth-auth-server-metadata-url must use HTTPS or loopback HTTP",
        ),
        (&["--oauth-scope="], "--oauth-scope must not be empty"),
        (
            &["--oauth-scope", " \t "],
            "--oauth-scope must not be empty",
        ),
        (
            &["--oauth-scope", "--timeout", "1"],
            "--oauth-scope needs a value",
        ),
    ];
    for (flags, expected) in cases {
        let mut args = vec!["login", "remote"];
        args.extend_from_slice(flags);
        let result = fixture.run(&args).await;
        assert_ne!(result.status, 0, "{flags:?}");
        assert!(result.stderr.contains(expected), "{}", result.stderr);
        assert!(result.stdout.is_empty());
        assert!(result.opened_urls.is_empty());
        assert!(!marker.exists(), "the configured header command ran");
        fixture.assert_no_login_side_effects();
    }
}

#[tokio::test]
async fn accepts_both_value_forms_for_each_oauth_flag() {
    let fixture = Fixture::new(json!({"url": "http://127.0.0.1:1/mcp"}));
    for flags in [
        &[
            "--oauth-scope",
            "new:read new:write",
            "--oauth-callback-url",
            "http://localhost:9876/new-callback",
            "--oauth-auth-server-metadata-url",
            "https://new.example/metadata?tenant=fixture",
        ][..],
        &[
            "--oauth-scope=new:read new:write",
            "--oauth-callback-url=http://localhost:9876/new-callback",
            "--oauth-auth-server-metadata-url=https://new.example/metadata?tenant=fixture",
        ],
    ] {
        let mut args = vec!["login", "missing"];
        args.extend_from_slice(flags);
        let result = fixture.run(&args).await;
        assert_eq!(result.status, 1);
        assert!(
            result.stderr.contains("No MCP server named \"missing\""),
            "{}",
            result.stderr
        );
        assert!(result.opened_urls.is_empty());
        fixture.assert_no_login_side_effects();
    }
}

#[tokio::test]
async fn help_lists_oauth_flags_without_starting_login() {
    let marker_dir = tempfile::tempdir().unwrap();
    let marker = marker_dir.path().join("connected");
    let fixture = Fixture::new(unused_server(&marker));
    for args in [
        &["--help"][..],
        &["login", "remote", "--oauth-callback-url=", "--help"],
    ] {
        let result = fixture.run(args).await;
        assert_eq!(result.status, 0);
        assert!(result.stderr.is_empty(), "{}", result.stderr);
        for flag in [
            "--oauth-scope <scope>",
            "--oauth-callback-url <url>",
            "--oauth-auth-server-metadata-url <url>",
        ] {
            assert!(result.stdout.contains(flag), "missing {flag}");
        }
        assert!(result.opened_urls.is_empty());
        assert!(!marker.exists(), "the configured header command ran");
        fixture.assert_no_login_side_effects();
    }
}

#[tokio::test]
async fn login_uses_overrides_for_discovery_and_authorization_then_cancels() {
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            eprintln!("Skipping the OAuth HTTP round trip: {error}");
            return;
        }
        Err(error) => panic!("Could not bind the OAuth mock server: {error}"),
    };
    let mock = MockServer::builder().listener(listener).start().await;
    let origin = mock.uri();
    let mcp_url = format!("{origin}/mcp");
    let metadata_path = "/.well-known/oauth-authorization-server/override";
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("WWW-Authenticate", "Bearer scope=\"mcp:challenge\""),
        )
        .expect(1..)
        .mount(&mock)
        .await;
    Mock::given(method("GET"))
        .and(path("/.well-known/oauth-protected-resource/mcp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "resource": mcp_url,
            "authorization_servers": [origin],
        })))
        .expect(1)
        .mount(&mock)
        .await;
    Mock::given(method("GET"))
        .and(path(metadata_path))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}/override-authorize"),
            "token_endpoint": format!("{origin}/token"),
            "response_types_supported": ["code"],
            "code_challenge_methods_supported": ["S256"],
        })))
        .expect(1)
        .mount(&mock)
        .await;
    Mock::given(path("/configured-metadata"))
        .respond_with(ResponseTemplate::new(404))
        .expect(0)
        .mount(&mock)
        .await;

    let fixture = Fixture::new(json!({
        "url": mcp_url,
        "oauth": {
            "clientId": "configured-client",
            "scope": "old:read",
            "callbackUrl": "http://127.0.0.1/old-callback",
            "authServerMetadataUrl": format!("{origin}/configured-metadata"),
        },
    }));
    let result = tokio::time::timeout(
        Duration::from_secs(12),
        fixture.run(&[
            "login",
            "remote",
            "--timeout",
            "2",
            "--oauth-scope=new:read new:write",
            "--oauth-callback-url",
            "http://localhost/new-callback",
            &format!("--oauth-auth-server-metadata-url={origin}{metadata_path}"),
        ]),
    )
    .await
    .expect("login must return after cancellation");
    assert_eq!(result.status, 1, "{}", result.stderr);
    assert!(
        result.stderr.contains("was cancelled or not completed"),
        "{}",
        result.stderr
    );
    let [opened] = result.opened_urls.as_slice() else {
        panic!(
            "Expected one authorization URL. CLI output: {}",
            result.stdout
        );
    };
    let authorization = Url::parse(opened).unwrap();
    assert_eq!(authorization.origin().ascii_serialization(), origin);
    assert_eq!(authorization.path(), "/override-authorize");
    let query: std::collections::HashMap<_, _> = authorization.query_pairs().collect();
    assert_eq!(query["scope"], "new:read new:write mcp:challenge");
    assert_eq!(query["client_id"], "configured-client");
    let redirect = Url::parse(&query["redirect_uri"]).unwrap();
    assert_eq!(redirect.scheme(), "http");
    assert_eq!(redirect.host_str(), Some("localhost"));
    assert_eq!(redirect.path(), "/new-callback");
    assert!(redirect.port().is_some());
    fixture.assert_configs_unchanged();
    mock.verify().await;
}
