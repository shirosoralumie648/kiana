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

fn image(data: &str) -> UserContentBlock {
    UserContentBlock::Image(kiana_ai::types::ImageContent {
        data: data.into(),
        mime_type: "image/png".into(),
        ..Default::default()
    })
}

#[test]
fn ordered_multimodal_archive_keeps_block_positions_and_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store, "one".into(), 100);
    let mut result = output("");
    result.content = vec![
        image("A"),
        block(format!("caption-one\n{}", "first filler\n".repeat(300))),
        image("B"),
        block(format!("{}caption-two", "second filler\n".repeat(300))),
    ];
    assert!(archive.budget("example", &mut result));
    assert!(matches!(&result.content[0], UserContentBlock::Image(i) if i.data == "A"));
    assert!(
        matches!(&result.content[1], UserContentBlock::Text(t) if t.text.contains("caption-one") && t.text.contains("[…]"))
    );
    assert!(matches!(&result.content[2], UserContentBlock::Image(i) if i.data == "B"));
    assert!(
        matches!(&result.content[3], UserContentBlock::Text(t) if t.text.contains("caption-two") && t.text.contains("[…]"))
    );
    let uri = result.details["outputArchive"]["uri"].as_str().unwrap();
    let record = archive.page(uri, 1, 2000, 50_000).unwrap().text;
    assert!(record.contains("[text block 1,"));
    assert!(record.contains("[text block 3,"));
    assert!(!record.contains("image/png"));
}

#[test]
fn short_and_adjacent_text_blocks_keep_order() {
    let dir = tempfile::tempdir().unwrap();
    let archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(dir.path(), "session").unwrap()),
        "one".into(),
        8000,
    );
    let mut result = output("");
    result.content = vec![image("A"), block("short".into()), block("next".into())];
    let original = result.content.clone();
    assert!(!archive.budget("example", &mut result));
    assert_eq!(result.content, original);
    let archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(dir.path(), "second").unwrap()),
        "two".into(),
        80,
    );
    result.content = vec![block("a".repeat(500)), block("b".repeat(500))];
    assert!(archive.budget("example", &mut result));
    assert!(matches!(&result.content[0], UserContentBlock::Text(t) if t.text.contains('a')));
    assert!(matches!(&result.content[1], UserContentBlock::Text(t) if t.text.contains('b')));
}

#[test]
fn failed_archive_still_marks_each_omission_and_redacts_cross_block_secret() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("not-a-directory");
    std::fs::write(&base, "file").unwrap();
    let archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(base, "session").unwrap()),
        "one".into(),
        100,
    );
    let mut result = output("");
    result.content = vec![
        image("A"),
        block(format!("TOKEN=example_{}", "x".repeat(1000))),
        image("B"),
        block(format!(
            "secret_tail_marker{}\n{}",
            "y".repeat(1000),
            "tail ".repeat(1000)
        )),
    ];
    assert!(archive.budget("example", &mut result));
    assert!(
        matches!(&result.content[1], UserContentBlock::Text(t) if t.text.contains("存档失败") && !t.text.contains("example_"))
    );
    assert!(
        matches!(&result.content[3], UserContentBlock::Text(t) if t.text.contains("[…]") && !t.text.contains("secret_tail_marker"))
    );
    assert!(result.details.get("outputArchive").is_none());
}

#[test]
fn many_blocks_use_one_global_omission_without_linear_text_growth() {
    let dir = tempfile::tempdir().unwrap();
    let archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(dir.path(), "session").unwrap()),
        "one".into(),
        20,
    );
    let mut result = output("");
    result.content = (0..100)
        .flat_map(|_| [image("A"), block("caption ".repeat(100))])
        .collect();
    assert!(archive.budget("example", &mut result));
    assert_eq!(
        result
            .content
            .iter()
            .filter(|b| matches!(b, UserContentBlock::Image(_)))
            .count(),
        100
    );
    let texts: Vec<_> = result
        .content
        .iter()
        .filter_map(|b| match b {
            UserContentBlock::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 1);
    assert!(estimate_plain_text_tokens(texts[0]) <= 20);
    assert!(!texts[0].contains("caption"));
}

#[test]
fn secret_split_across_text_blocks_is_not_exposed_in_preview_or_archive() {
    let dir = tempfile::tempdir().unwrap();
    let archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(dir.path(), "session").unwrap()),
        "one".into(),
        200,
    );
    let mut result = output("");
    result.content = vec![
        block(format!("{}TOKEN=example_", "filler ".repeat(300))),
        block(format!("secret_value\n{}", "filler ".repeat(300))),
    ];
    assert!(archive.budget("example", &mut result));
    let joined: String = result
        .content
        .iter()
        .filter_map(|b| match b {
            UserContentBlock::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(!joined.contains("example_"));
    assert!(!joined.contains("secret_value"));
    let uri = result.details["outputArchive"]["uri"].as_str().unwrap();
    let record = archive.page(uri, 1, 100, 50_000).unwrap().text;
    assert!(!record.contains("example_"));
    assert!(!record.contains("secret_value"));
}

#[test]
fn unavailable_archive_does_not_remove_in_place_omission_markers() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store.clone(), "one".into(), 120);
    let mut result = output("");
    result.content = vec![
        image("A"),
        block(format!("first {}", "a".repeat(1000))),
        image("B"),
        block(format!("{} last", "b".repeat(1000))),
    ];
    assert!(archive.budget("example", &mut result));
    let uri = result.details["outputArchive"]["uri"].as_str().unwrap();
    let handle = store.resolve(uri).unwrap();
    std::fs::remove_file(handle.path).unwrap();
    assert!(archive.page(uri, 1, 20, 4096).is_err());
    assert!(matches!(&result.content[1], UserContentBlock::Text(t) if t.text.contains("[…]")));
    assert!(matches!(&result.content[3], UserContentBlock::Text(t) if t.text.contains("[…]")));
}

#[test]
fn many_tiny_blocks_do_not_evade_the_shared_budget() {
    let dir = tempfile::tempdir().unwrap();
    let archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(dir.path(), "session").unwrap()),
        "one".into(),
        20,
    );
    let mut result = output("");
    result.content = (0..30).map(|_| block("x".into())).collect();
    assert!(archive.budget("example", &mut result));
    assert_eq!(result.content.len(), 1);
}

#[test]
fn multi_block_shell_does_not_claim_structured_output_as_archived() {
    let dir = tempfile::tempdir().unwrap();
    let archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(dir.path(), "session").unwrap()),
        "one".into(),
        100,
    );
    let mut result = output("");
    result.content = vec![image("A"), block("tail ".repeat(300))];
    result.structured_content =
        Some(json!({"output": "full output ".repeat(1000), "truncated": false, "exit_code": 0}));
    assert!(archive.budget("bash", &mut result));
    assert_eq!(result.details["outputArchive"]["complete"], false);
    assert!(
        matches!(&result.content[1], UserContentBlock::Text(t) if t.text.contains("原文可能不完整"))
    );
}

#[test]
fn zero_budget_uses_metadata_instead_of_over_budget_text() {
    let dir = tempfile::tempdir().unwrap();
    let archive = OutputArchive::new(
        Arc::new(ArtifactStore::new(dir.path(), "session").unwrap()),
        "one".into(),
        0,
    );
    let mut result = output("");
    result.content = vec![
        image("A"),
        block("caption".into()),
        image("B"),
        block("other".into()),
    ];
    assert!(archive.budget("example", &mut result));
    assert!(matches!(&result.content[1], UserContentBlock::Text(t) if t.text.is_empty()));
    assert_eq!(result.details["allTextOmitted"], true);
    assert!(result.details["outputArchive"]["uri"].is_string());
}

#[test]
fn pruned_multimodal_preview_can_recover_original_in_same_scope() {
    use kiana_agent_core::types::AgentMessage;
    use kiana_ai::types::{Message, ToolResultMessage};
    use kiana_session_core::compaction::pruning::{
        PruneConfig, enforce_aggregate_tool_result_budget, message_entry, tool_result_message,
        tool_result_text,
    };

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let archive = OutputArchive::new(store.clone(), "one".into(), 1200);
    let mut result = output("");
    result.content = vec![
        image("A"),
        block(format!("caption-one {}", "alpha ".repeat(5000))),
        image("B"),
        block(format!("{} caption-two", "beta ".repeat(5000))),
    ];
    assert!(archive.budget("example", &mut result));
    let original_uri = result.details["outputArchive"]["uri"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        archive
            .page(&original_uri, 1, 10, 4096)
            .unwrap()
            .text
            .contains("caption-one")
    );
    let tool_result = ToolResultMessage {
        role: Default::default(),
        tool_call_id: "call-1".into(),
        tool_name: "example".into(),
        content: result.content,
        details: Some(result.details),
        usage: None,
        nested_calls: None,
        is_error: false,
        timestamp: 0,
        duration_ms: None,
    };
    let entries = vec![kiana_session_core::session_manager::SessionEntry::Message(
        message_entry(
            "entry",
            None,
            AgentMessage::Standard(Message::ToolResult(tool_result)),
        ),
    )];
    let config = PruneConfig {
        archive: Some(archive.projection()),
        ..Default::default()
    };
    let outcome = enforce_aggregate_tool_result_budget(&entries, 500, Some(&store), &config);
    assert_eq!(outcome.cleared.len(), 1);
    let notice = tool_result_text(tool_result_message(&outcome.entries[0]).unwrap());
    // Replay the pruned result through the provider conversion without any HTTP call.
    let replay = tool_result_message(&outcome.entries[0]).unwrap().clone();
    let wire = kiana_ai::api::mistral_conversations::to_chat_messages(
        &[Message::ToolResult(replay)],
        true,
    );
    assert_eq!(wire[0]["content"][0]["text"], notice);
    assert_eq!(wire[0]["content"].as_array().unwrap().len(), 1);
    let projected_uri = notice
        .strip_prefix("[archive ")
        .unwrap()
        .split_once(' ')
        .unwrap()
        .0;
    let recovered_preview = archive.page(projected_uri, 1, 100, 50_000).unwrap().text;
    assert!(recovered_preview.contains(&original_uri));
    assert!(recovered_preview.contains("[image block 0: omitted]"));
    assert!(recovered_preview.contains("[image block 2: omitted]"));
    assert!(
        archive
            .page(&original_uri, 1, 10, 4096)
            .unwrap()
            .text
            .contains("caption-one")
    );
    let other = OutputArchive::new(store, "two".into(), 1200);
    assert!(other.page(&original_uri, 1, 10, 4096).is_err());

    // If the projected archive cannot be persisted, pruning must leave the
    // original preview (and its reference) untouched.
    let bad_base = dir.path().join("not-a-directory");
    std::fs::write(&bad_base, "file").unwrap();
    let bad_store = Arc::new(ArtifactStore::new(bad_base, "session").unwrap());
    let bad_config = PruneConfig {
        archive: Some(OutputArchive::new(bad_store, "one".into(), 1200).projection()),
        ..Default::default()
    };
    let failed = enforce_aggregate_tool_result_budget(&entries, 500, None, &bad_config);
    assert!(failed.cleared.is_empty());
    assert!(
        tool_result_text(tool_result_message(&failed.entries[0]).unwrap()).contains(&original_uri)
    );
}

#[test]
fn tiny_budgets_stay_bounded_and_failed_saves_remove_old_reference() {
    let dir = tempfile::tempdir().unwrap();
    for limit in 0..=4 {
        let base = dir.path().join(format!("invalid-{limit}"));
        std::fs::write(&base, "file").unwrap();
        let archive = OutputArchive::new(
            Arc::new(ArtifactStore::new(base, "session").unwrap()),
            "one".into(),
            limit,
        );
        let mut result = output("");
        result.content = vec![
            image("A"),
            block("first ".repeat(100)),
            image("B"),
            block("second ".repeat(100)),
        ];
        result.details =
            json!({"outputArchive": {"uri":"artifact://stale"}, "allTextOmitted":false});
        assert!(archive.budget("example", &mut result));
        assert!(result.details.get("outputArchive").is_none());
        assert_eq!(result.details["allTextOmitted"], true);
        let text: String = result
            .content
            .iter()
            .filter_map(|item| match item {
                UserContentBlock::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(estimate_plain_text_tokens(&text) <= limit);
        if limit == 0 {
            assert!(text.is_empty());
        }
        if limit >= 2 {
            assert!(text.contains("省略"));
        }
        assert!(!text.contains("first") && !text.contains("second"));
    }
}
