use crate::file_tools_test_support;

use std::fs;

use file_tools_test_support::{TestContext, execute, text_output};
use kiana_tools::ls::{DEFAULT_MAX_ENTRIES, LsToolOptions, create_ls_tool_definition};
use serde_json::{Value, json};
use tempfile::TempDir;

async fn list(max_entries: Option<usize>, count: usize, params: Value) -> (String, Value) {
    let temp = TempDir::new().unwrap();
    for index in 0..count {
        fs::write(temp.path().join(format!("entry-{index:03}.txt")), "").unwrap();
    }
    let definition = create_ls_tool_definition(
        temp.path().to_string_lossy(),
        Some(LsToolOptions {
            max_entries,
            ..Default::default()
        }),
    );
    let result = execute(&definition, params, &TestContext::new(temp.path()))
        .await
        .unwrap();
    (text_output(&result), result.details)
}

fn assert_limit(text: &str, details: &Value, expected: usize) {
    let (entries, notice) = text.split_once("\n\n").unwrap();
    let names: Vec<_> = (0..expected)
        .map(|index| format!("entry-{index:03}.txt"))
        .collect();
    assert_eq!(entries, names.join("\n"));
    assert!(notice.contains(&format!(
        "{expected} entries limit reached. Use limit={} for more",
        expected * 2
    )));
    assert_eq!(details["entryLimitReached"], json!(expected));
}

#[tokio::test]
async fn ls_max_entries_caps_entries_when_limit_is_unspecified() {
    let (text, details) = list(Some(3), 5, json!({})).await;
    assert_limit(&text, &details, 3);
}

#[tokio::test]
async fn ls_max_entries_explicit_limit_overrides_configured_default() {
    let (text, details) = list(Some(3), 5, json!({ "limit": 4 })).await;
    assert_limit(&text, &details, 4);
}

#[tokio::test]
async fn ls_max_entries_defaults_to_500() {
    assert!(LsToolOptions::default().max_entries.is_none());
    assert_eq!(DEFAULT_MAX_ENTRIES, 500);
    let (text, details) = list(None, 501, json!({})).await;
    assert_limit(&text, &details, 500);
}
