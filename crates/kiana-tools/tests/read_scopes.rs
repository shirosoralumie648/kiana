use crate::file_tools_test_support;

use std::fs;
use std::sync::Arc;

use file_tools_test_support::{TestContext, execute, text_output};
use kiana_tools::edit::{EditToolOptions, create_edit_tool_definition};
use kiana_tools::read::{
    FILE_UNCHANGED_STUB, PriorReadStatus, ReadStateRegistry, ReadToolOptions,
    create_read_tool_definition, with_read_scope,
};
use kiana_tools::write::{WriteToolOptions, create_write_tool_definition};
use serde_json::json;
use tempfile::TempDir;

#[tokio::test]
async fn concurrent_subagent_reads_keep_distinct_write_baselines() {
    let directory = TempDir::new().unwrap();
    let cwd = directory.path().to_string_lossy();
    let path = directory.path().join("shared.txt");
    fs::write(&path, "original\n").unwrap();
    let registry = Arc::new(ReadStateRegistry::new());
    let ctx = TestContext::new(directory.path());
    let read = create_read_tool_definition(
        &*cwd,
        Some(ReadToolOptions {
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );
    let write = create_write_tool_definition(
        &*cwd,
        Some(WriteToolOptions {
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );
    let edit = create_edit_tool_definition(
        &*cwd,
        Some(EditToolOptions {
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );

    let call_read =
        |scope| with_read_scope(scope, execute(&read, json!({"path": "shared.txt"}), &ctx));
    let (a, b) = tokio::join!(call_read("A"), call_read("B"));
    for result in [a, b] {
        assert_eq!(text_output(&result.unwrap()), "1\toriginal");
    }
    assert_eq!(
        text_output(&call_read("A").await.unwrap()),
        FILE_UNCHANGED_STUB
    );
    assert_eq!(
        text_output(&call_read("B").await.unwrap()),
        FILE_UNCHANGED_STUB
    );

    with_read_scope(
        "A",
        execute(
            &write,
            json!({"path": "shared.txt", "content": "updated\n"}),
            &ctx,
        ),
    )
    .await
    .unwrap();
    let stale = with_read_scope(
        "B",
        execute(
            &edit,
            json!({
                "path": "shared.txt",
                "edits": [{"oldText": "updated", "newText": "stale"}]
            }),
            &ctx,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(stale.name.as_deref(), Some("FileChangedSinceRead"));
    let stale = with_read_scope(
        "B",
        execute(
            &write,
            json!({"path": "shared.txt", "content": "stale\n"}),
            &ctx,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(stale.name.as_deref(), Some("FileChangedSinceRead"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "updated\n");
    assert_eq!(registry.check_prior_read(&path), PriorReadStatus::Missing);
}

#[tokio::test]
async fn fork_copies_baselines_and_requires_delivery_before_the_child_stub() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("shared.txt");
    fs::write(&path, "original").unwrap();
    let registry = Arc::new(ReadStateRegistry::new());
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );
    let ctx = TestContext::new(directory.path());
    let call_read =
        |scope| with_read_scope(scope, execute(&read, json!({"path": "shared.txt"}), &ctx));

    assert_eq!(
        text_output(&call_read("parent").await.unwrap()),
        "1\toriginal"
    );
    registry.fork_scope("parent", "child");
    assert!(matches!(
        registry.scope("child").check_prior_read(&path),
        PriorReadStatus::Fresh(_)
    ));
    assert_eq!(
        text_output(&call_read("child").await.unwrap()),
        "1\toriginal"
    );

    registry.clear_scope("child");
    assert_eq!(
        registry.scope("child").check_prior_read(&path),
        PriorReadStatus::Missing
    );
    assert_eq!(
        text_output(&call_read("parent").await.unwrap()),
        FILE_UNCHANGED_STUB
    );
}

#[tokio::test]
async fn session_identity_from_the_execution_context_selects_the_baseline() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("source.txt");
    fs::write(&path, "context").unwrap();
    let registry = Arc::new(ReadStateRegistry::new());
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );
    let first = TestContext::with_session(directory.path());
    let second = TestContext::with_session(directory.path());
    let params = json!({"path": "source.txt"});
    for ctx in [&first, &second] {
        let initial = execute(&read, params.clone(), ctx).await.unwrap();
        assert_eq!(text_output(&initial), "1\tcontext");
        let scope = registry.scope(ctx.session_manager().get_session_id());
        assert!(matches!(
            scope.check_prior_read(&path),
            PriorReadStatus::Fresh(_)
        ));
        let repeated = execute(&read, params.clone(), ctx).await.unwrap();
        assert_eq!(text_output(&repeated), FILE_UNCHANGED_STUB);
    }
    assert_eq!(registry.check_prior_read(&path), PriorReadStatus::Missing);
}
