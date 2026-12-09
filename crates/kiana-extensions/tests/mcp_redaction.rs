use std::path::Path;
use std::sync::{Arc, Mutex};

use kiana_extensions::builtins::mcp::cli::{McpCommandOptions, run_mcp_command};
use serde_json::json;

async fn list(dir: &Path, args: &[&str], expected_status: i32) -> String {
    let output = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&output);
    let mut options = McpCommandOptions::new(dir.to_path_buf(), dir.to_path_buf());
    options.log = Some(Arc::new(move |line| {
        sink.lock().unwrap().push(line.to_string());
    }));
    options.error = options.log.clone();
    let status = run_mcp_command(args.iter().map(|arg| arg.to_string()).collect(), options).await;
    let output = output.lock().unwrap().join("\n");
    assert_eq!(status, expected_status, "{output}");
    output.replace(dir.to_str().unwrap(), "<test-dir>")
}

#[tokio::test]
async fn mcp_list_redaction() {
    let dir = tempfile::tempdir().unwrap();
    let config = json!({
        "mcpServers": {
            "remote": {
                "url": "https://user:pass@mcp.example.com/sse?token=abc#frag",
                "headers": {
                    "Authorization": "Bearer sk-live-1234567890abcdef",
                    "X-Trace": "1",
                    "X-Cmd": "!curl -s https://bad"
                },
                "oauth": {"clientId": "demo", "clientSecret": "mock-oauth-value"},
                "enabled": false
            },
            "local": {
                "command": "node",
                "args": ["server.mjs", "--api-key", "sk-abc", "--token=inline-value", "--port", "3000"],
                "env": {"GITHUB_TOKEN": "ghp_xxx", "MODE": "dev"},
                "enabled": false
            }
        }
    });
    let config_file = dir.path().join("mcp.json");
    let original = kiana_json::stringify(&config);
    std::fs::write(&config_file, &original).unwrap();

    let human = list(dir.path(), &["list"], 0).await;
    let json = list(dir.path(), &["list", "--json"], 0).await;
    let output = format!("{human}\n\n{json}");
    for secret in [
        "pass",
        "token=abc",
        "sk-live",
        "ghp_",
        "curl -s",
        "sk-abc",
        "inline-value",
        "mock-oauth-value",
    ] {
        assert!(!output.contains(secret), "{output}");
    }
    assert_eq!(std::fs::read_to_string(&config_file).unwrap(), original);
    insta::assert_snapshot!("mcp_list_redaction", output);
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_list_redacts_configured_secrets_echoed_to_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let config = json!({
        "mcpServers": {
            "mock": {
                "command": "/bin/sh",
                "args": ["-c", "printf 'probe %s %s\\n' \"$2\" \"$TEST_TOKEN\" >&2; exit 1", "mock", "--api-key", "short-arg"],
                "env": {"TEST_TOKEN": "short-env"}
            }
        }
    });
    std::fs::write(dir.path().join("mcp.json"), kiana_json::stringify(&config)).unwrap();

    let human = list(dir.path(), &["list"], 1).await;
    let json = list(dir.path(), &["list", "--json"], 1).await;
    for output in [human, json] {
        assert!(output.contains("probe *** ***"), "{output}");
        assert!(!output.contains("short-arg"), "{output}");
        assert!(!output.contains("short-env"), "{output}");
    }
}
