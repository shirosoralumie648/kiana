use std::fs::{self, OpenOptions};

use kiana_extensions::builtins::mcp::log::McpServerLog;
use serde_json::json;

#[test]
fn mcp_log_redacts_secrets() {
    const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp.log");
    let rotated = dir.path().join("mcp.log.1");
    let data = json!({
        "data": "Authorization: Bearer sk-test-abcdefghijklmnop\nAWS AKIAABCDEFGHIJKLMNOP\nMY_SECRET=hunter2\nready"
    });
    let assert_redacted = |content: &str| {
        for secret in [
            "sk-test-abcdefghijklmnop",
            "AKIAABCDEFGHIJKLMNOP",
            "hunter2",
        ] {
            assert!(!content.contains(secret));
        }
        assert_eq!(content.matches("[REDACTED:").count(), 3);
        assert!(content.ends_with("    ready\n"));
    };

    McpServerLog::new(&path).write("mock", &data);
    assert_redacted(&fs::read_to_string(&path).unwrap());
    assert!(!rotated.exists());

    // Seed an existing file past the write-time rotation threshold.
    let file = OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(MAX_LOG_BYTES + 1).unwrap();
    drop(file);
    McpServerLog::new(&path).write("mock", &data);
    assert_eq!(fs::metadata(&rotated).unwrap().len(), MAX_LOG_BYTES + 1);
    assert!(fs::metadata(&path).unwrap().len() <= MAX_LOG_BYTES);
    assert_redacted(&fs::read_to_string(&path).unwrap());
}
