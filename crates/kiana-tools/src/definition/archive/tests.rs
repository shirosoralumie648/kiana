use super::*;
use std::io::Write;

fn output(text: &str) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: vec![block(text.to_string())],
        details: json!({}),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn text(result: &AgentToolResult<JsonValue>) -> &str {
    let UserContentBlock::Text(block) = &result.content[0] else {
        panic!("missing preview")
    };
    &block.text
}

#[test]
fn write_once_preview_scope_and_retrieval() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(Arc::clone(&store), "one".into(), 8000);
    let original = (1..=3000)
        .map(|i| format!("第{i}行 归档内容\n"))
        .collect::<String>();
    let mut result = output(&original);
    assert!(archive.budget("example", &mut result));
    assert_eq!(text(&result).lines().count(), 81);
    assert!(!text(&result).contains("第2000行"));
    let reference = result.details["outputArchive"]["uri"].as_str().unwrap();
    let page = archive
        .read(reference, &json!({"offset":1999,"limit":3}))
        .unwrap();
    assert!(text(&page).contains("第2000行"));
    assert!(!text(&page).contains("第2002行"));
    assert_eq!(page.details["nextOffset"], 2002);
    let other = OutputArchive::new(store, "two".into(), 8000);
    for id in [
        reference,
        "artifact://one-../../private",
        "artifact://1",
        "bad",
    ] {
        assert!(other.read(id, &json!({})).is_err());
    }
    assert!(archive.read(reference, &json!({"offset":0})).is_err());
    assert!(archive.read(reference, &json!({"limit":0})).is_err());
    assert!(!archive.budget("read", &mut result));
}

#[test]
fn shell_archives_unabridged_redacted_text_and_keeps_status() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(Arc::clone(&store), "one".into(), 350);
    let mut result = output("tail only");
    result.is_error = Some(true);
    result.structured_content = Some(json!({
        "output":format!("TOKEN=example_secret_value\n{}tail\n", "middle\n".repeat(2000)),
        "truncated":false, "exit_code":42, "wall_time_seconds":1.5
    }));
    assert!(archive.budget("bash", &mut result));
    assert!(!text(&result).contains("example_secret_value"));
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.structured_content.as_ref().unwrap()["exit_code"], 42);
    assert_eq!(result.details["outputArchive"]["redacted"], true);
    assert_eq!(result.details["outputArchive"]["lines"], 2002);
    let reference = result.details["outputArchive"]["uri"].as_str().unwrap();
    assert!(
        !archive
            .page(reference, 1, 2, 1000)
            .unwrap()
            .text
            .contains("example_secret_value")
    );
}

#[test]
fn large_spool_reads_the_descriptor_and_ignores_untrusted_path() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store, "one".into(), 8000);
    let mut file = tempfile::tempfile().unwrap();
    for i in 1..=5000 {
        writeln!(file, "line {i} {}", "x".repeat(240)).unwrap();
    }
    let mut result = output("tail");
    result.details = json!({"fullOutputPath":"/do/not/open"});
    assert!(archive.archive_spool("bash", file, &mut result));
    assert!(result.details.get("fullOutputPath").is_none());
    let reference = result.details["outputArchive"]["uri"].as_str().unwrap();
    assert!(
        archive
            .page(reference, 2500, 1, 1000)
            .unwrap()
            .text
            .starts_with("line 2500 ")
    );
    assert_eq!(result.details["outputArchive"]["lines"], 5000);
    assert!(text(&result).starts_with("line 1 "));
    assert!(text(&result).contains("\nline 5000 "));
}
