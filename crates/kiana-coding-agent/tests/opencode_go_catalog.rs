//! The real CLI must resolve a selected Go model without a generated models.json.

use crate::ops_support;

use ops_support::{Workspace, code};
use serde_json::json;
use std::fs;

#[test]
fn configured_go_account_discovers_the_local_cache_and_user_overlays_win() {
    let workspace = Workspace::new();
    let cache = workspace.root().join("test-cache");
    fs::create_dir_all(cache.join("opencode")).unwrap();
    let catalog = json!({"opencode-go":{
        "id":"opencode-go","api":"https://opencode.ai/inference/go/openai/v1",
        "npm":"@ai-sdk/openai-compatible",
        "models":{"test-future-31":{
            "id":"test-future-31","name":"Future 31","tool_call":true,
            "limit":{"context":65536,"output":8192},
            "modalities":{"input":["text"],"output":["text"]}
        }}
    }});
    fs::write(
        cache.join("opencode/models.json"),
        kiana_json::stringify_native(&catalog),
    )
    .unwrap();
    let list = || {
        let output = ops_support::run(workspace.command().env("XDG_CACHE_HOME", &cache).args([
            "--offline",
            "--no-extensions",
            "--no-mcp",
            "--list-models",
            "opencode-go",
        ]));
        code(&output, 0);
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(!list().contains("test-future-31"));
    fs::write(
        workspace.agent.join("auth.json"),
        r#"{"opencode-go":{"type":"api_key","key":"offline-test-go-key"}}"#,
    )
    .unwrap();
    let models = list();
    assert!(models.contains("test-future-31"), "{models}");
    assert!(!models.contains("offline-test-go-key"));
    assert!(!workspace.agent.join("models.json").exists());
    fs::create_dir_all(workspace.agent.join("models.d")).unwrap();
    fs::write(workspace.agent.join("models.d/explicit.json"),
        r#"{"schemaVersion":2,"providers":{"opencode-go":{"baseUrl":"https://custom.invalid/v1","api":"openai-completions","models":{"explicit-chat":{"mode":"define","contextWindow":32000,"maxOutputTokens":8192}}}}}"#).unwrap();
    let explicit = list();
    assert!(
        explicit.contains("explicit-chat") && !explicit.contains("test-future-31"),
        "{explicit}"
    );
}
