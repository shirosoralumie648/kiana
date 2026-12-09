mod file_tools_test_support;

use std::fs;
use std::sync::Arc;

use file_tools_test_support::{TestContext, execute, text_output};
use kiana_tools::read::{
    PriorReadStatus, ReadStateRegistry, ReadTextSettings, ReadToolOptions,
    create_read_tool_definition,
};
use serde_json::json;
use tempfile::TempDir;

#[tokio::test]
async fn large_text_pages_keep_line_numbers_and_exact_edit_coverage() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("build.log");
    let log: String = (1..=4_000)
        .map(|line| format!("match {line:04} {}\r\n", "中".repeat(48)))
        .collect();
    assert!(log.len() > 300 * 1024);
    fs::write(&path, log).unwrap();

    let registry = Arc::new(ReadStateRegistry::new());
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );
    let context = TestContext::new(directory.path());
    let page = text_output(
        &execute(
            &read,
            json!({"path": "build.log", "offset": 3100, "limit": 2}),
            &context,
        )
        .await
        .unwrap(),
    );
    assert!(page.starts_with(&format!(
        "3100\tmatch 3100 {}\n3101\tmatch 3101 ",
        "中".repeat(48)
    )));
    assert!(!page.contains("match 3102"));
    assert!(!page.contains('\r'));
    let PriorReadStatus::Fresh(record) = registry.check_prior_read(&path) else {
        panic!("the page must record a fresh digest for the entire file");
    };
    assert!(record.covers(3100, 3101));
    assert!(!record.covers(3099, 3101));
    assert!(!record.covers(3100, 3102));
}

#[tokio::test]
async fn large_source_outline_returns_signatures_without_authorizing_folded_lines() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("large.rs");
    let mut source = String::from("pub struct First;\n\npub fn hidden() {\n");
    source.push_str(&"    let _hidden_value = 7;\n".repeat(13_000));
    source.push_str("}\n\npub fn target() {\n    println!(\"visible target\");\n}\n");
    assert!(source.len() > 300 * 1024);
    fs::write(&path, source).unwrap();

    let registry = Arc::new(ReadStateRegistry::new());
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            text: ReadTextSettings {
                max_output_bytes: 600,
                ..Default::default()
            },
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );
    let context = TestContext::new(directory.path());
    let result = execute(&read, json!({"path": "large.rs"}), &context)
        .await
        .unwrap();
    let content = text_output(&result);
    assert_eq!(result.is_error, None);
    assert!(content.len() <= 600);
    assert!(content.contains("pub struct First"));
    assert!(content.contains("pub fn hidden()"));
    assert!(content.contains("pub fn target()"));
    assert!(content.contains("lines omitted"));
    assert!(!content.contains("_hidden_value"));
    let PriorReadStatus::Fresh(record) = registry.check_prior_read(&path) else {
        panic!("an AST preview must retain a verified digest");
    };
    assert!(record.covers(1, 1));
    assert!(!record.covers(4, 4));
}
