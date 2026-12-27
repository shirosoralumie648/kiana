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
    assert!(text(&result).lines().count() > 81);
    assert!(estimate_plain_text_tokens(text(&result)) <= 8000);
    assert!(!text(&result).contains("第2000行"));
    assert_eq!(result.details["outputArchive"]["complete"], true);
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
    assert_eq!(result.details["outputArchive"]["complete"], true);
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

/// 正文只显示末尾一段，但全部输出都存下来了：不能告诉用户和模型“原文已截断”。
#[test]
fn shell_output_cut_only_for_display_is_archived_as_complete() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store, "one".into(), 350);
    let mut result = output("tail only");
    result.details = json!({"truncation": {"truncated": true}});
    result.structured_content = Some(json!({
        "output": "line\n".repeat(3000), "truncated": false, "exit_code": 0, "wall_time_seconds": 0.2
    }));
    assert!(archive.budget("bash", &mut result));
    assert!(text(&result).contains("完整输出已存档"));
    assert_eq!(result.details["outputArchive"]["complete"], true);
    assert_eq!(result.details["outputArchive"]["lines"], 3000);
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

fn fixed_text_tool(name: &str, body: &str) -> kiana_agent_core::AgentTool {
    struct Fixed {
        text: String,
    }
    impl kiana_agent_core::AgentToolExecute for Fixed {
        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            _params: JsonValue,
            _signal: Option<&'a tokio_util::sync::CancellationToken>,
            _on_update: Option<kiana_agent_core::AgentToolUpdateCallback>,
        ) -> kiana_agent_core::types::BoxFuture<
            'a,
            Result<AgentToolResult<JsonValue>, kiana_agent_core::AgentToolError>,
        > {
            let mut result = output(&self.text);
            result.details = json!({"custom": "keep-me"});
            Box::pin(async move { Ok(result) })
        }
    }
    kiana_agent_core::AgentTool {
        name: name.to_string(),
        label: name.to_string(),
        description: "fixture".to_string(),
        parameters: json!({"type": "object"}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(Fixed {
            text: body.to_string(),
        }),
    }
}

#[test]
fn web_fetch_bypasses_output_archive_budget() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store, "one".into(), 100);
    let body = "网页原文段落 abcdefghij\n".repeat(4000);
    let mut result = output(&body);
    assert!(!archive.budget("web_fetch", &mut result));
    assert_eq!(text(&result), body);
    assert!(result.details.get("outputArchive").is_none());

    let mut other = output(&body);
    assert!(archive.budget("web_search", &mut other));
    assert_ne!(text(&other), body);
}

#[tokio::test]
async fn web_fetch_bypasses_budget_via_archive_execute_wrap() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store, "one".into(), 100);
    let body = "网页原文段落 abcdefghij\n".repeat(4000);

    let wrapped = wrap(
        fixed_text_tool("web_fetch", &body),
        false,
        Arc::new(move || Some(archive.clone())),
        None,
    );
    let result = wrapped
        .execute
        .execute("id", json!({}), None, None)
        .await
        .unwrap();
    assert_eq!(text(&result), body);
    assert_eq!(result.details, json!({"custom": "keep-me"}));
    assert!(!text(&result).contains("persisted-output"));
    assert!(!text(&result).contains("artifact://"));
    assert!(result.details.get("outputArchive").is_none());
    assert!(result.details.get("artifact").is_none());

    let other_archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(dir.path(), "session-other").unwrap()),
        "other".into(),
        100,
    );
    let wrapped_other = wrap(
        fixed_text_tool("other_tool", &body),
        false,
        Arc::new(move || Some(other_archive.clone())),
        None,
    );
    let other_result = wrapped_other
        .execute
        .execute("id", json!({}), None, None)
        .await
        .unwrap();
    assert_ne!(text(&other_result), body);
}

#[tokio::test]
async fn web_fetch_bypasses_budget_via_pm_output_budget_wrapper() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let body = "网页原文段落 abcdefghij\n".repeat(4000);

    let wrapped = crate::definition::wrap_agent_tool_with_output_budget(
        fixed_text_tool("web_fetch", &body),
        crate::definition::OutputBudgetOptions {
            store: Arc::clone(&store),
            shell_max_output_chars: None,
        },
    );
    let result = wrapped
        .execute
        .execute("id", json!({}), None, None)
        .await
        .unwrap();
    assert_eq!(text(&result), body);
    assert_eq!(result.details, json!({"custom": "keep-me"}));

    let other = crate::definition::wrap_agent_tool_with_output_budget(
        fixed_text_tool("not_web_fetch", &body),
        crate::definition::OutputBudgetOptions {
            store,
            shell_max_output_chars: None,
        },
    );
    let other_result = other
        .execute
        .execute("id", json!({}), None, None)
        .await
        .unwrap();
    assert_ne!(text(&other_result), body);
    assert!(
        text(&other_result).contains("persisted-output")
            || other_result.details.get("artifact").is_some()
            || text(&other_result).contains("artifact://")
    );
}

#[test]
fn web_fetch_leaves_read_artifact_paging_working() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(Arc::clone(&store), "one".into(), 100);
    let original = (1..=200)
        .map(|i| format!("第{i}行 归档内容\n"))
        .collect::<String>();
    let mut result = output(&original);
    assert!(archive.budget("read", &mut result));
    let reference = result.details["outputArchive"]["uri"].as_str().unwrap();
    let page = archive
        .read(reference, &json!({"offset": 199, "limit": 3}))
        .unwrap();
    assert!(text(&page).contains("第200行"));
    assert!(!text(&page).contains("第202行"));
}

#[test]
fn an_already_truncated_tool_output_is_not_labeled_complete() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store, "one".into(), 100);
    let original = "第一段".repeat(400);
    let mut result = output(&original);
    result.structured_content = Some(json!({
        "output": original, "truncated": true, "exit_code": 0, "wall_time_seconds": 0.2
    }));

    assert!(archive.budget("bash", &mut result));
    assert!(text(&result).contains("原文之前已截断"));
    assert!(!text(&result).contains("完整输出已存档"));
    assert_eq!(result.details["outputArchive"]["complete"], false);
}

#[test]
fn details_marking_an_already_truncated_output_are_not_labeled_complete() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    for details in [
        json!({"truncated": true}),
        json!({"truncation": {"truncated": true}}),
    ] {
        let archive = OutputArchive::new(Arc::clone(&store), "one".into(), 100);
        let mut result = output(&"第二段".repeat(400));
        result.details = details;
        assert!(archive.budget("bash", &mut result));
        assert!(text(&result).contains("原文之前已截断"));
        assert!(!text(&result).contains("完整输出已存档"));
        assert_eq!(result.details["outputArchive"]["complete"], false);
    }
}

#[test]
fn truncated_text_block_with_complete_structured_output_is_still_complete() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store, "one".into(), 100);
    let original = "第一段".repeat(400);
    let mut result = output(&original);
    result.structured_content = Some(json!({
        "output": original, "truncated": false, "exit_code": 0, "wall_time_seconds": 0.2
    }));
    result.details = json!({"truncation": {"truncated": true}});

    assert!(archive.budget("bash", &mut result));
    assert!(text(&result).contains("完整输出已存档"));
    assert_eq!(result.details["outputArchive"]["complete"], true);
}
