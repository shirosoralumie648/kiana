use crate::search_shell_test_support::{TestContext, execute, text_output};
use kiana_sandbox::{SandboxManager, SandboxPolicy};
use kiana_tools::bash::{BashToolOptions, create_bash_tool_definition};
use kiana_tools::read::{
    ReadStateRegistry, ReadToolOptions, create_read_tool_definition, with_read_scope,
};
use serde_json::json;
use std::sync::Arc;
use tempfile::TempDir;

#[cfg(unix)]
#[tokio::test]
async fn shell_reports_only_changes_during_call_in_its_read_scope() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let path = root.join("seen.txt");
    std::fs::write(&path, "original").unwrap();
    let state = Arc::new(ReadStateRegistry::new());
    let ctx = TestContext::new(root);
    let read = create_read_tool_definition(
        root.to_string_lossy(),
        Some(ReadToolOptions {
            read_state: Some(Arc::clone(&state)),
            ..Default::default()
        }),
    );
    with_read_scope("one", execute(&read, json!({"path":"seen.txt"}), &ctx))
        .await
        .unwrap();
    let shell = create_bash_tool_definition(
        root.to_string_lossy(),
        Some(BashToolOptions {
            sandbox: Some(Arc::new(SandboxManager::new(
                SandboxPolicy::danger_full_access(),
                root,
            ))),
            read_changes: Some((Arc::clone(&state), Arc::new(|_| true))),
            ..Default::default()
        }),
    );
    std::fs::write(&path, "external").unwrap();
    let run =
        |scope, command| with_read_scope(scope, execute(&shell, json!({"command":command}), &ctx));
    let unchanged = run("one", "touch seen.txt").await.unwrap();
    assert!(!text_output(&unchanged).contains("Previously read files"));
    let isolated = run("other", "printf isolated > seen.txt").await.unwrap();
    assert!(!text_output(&isolated).contains("Previously read files"));
    let changed = run("one", "printf changed > seen.txt").await.unwrap();
    assert!(text_output(&changed).contains("seen.txt"));
    assert!(text_output(&changed).contains("concurrent changes"));
    let deleted = run("one", "rm seen.txt").await.unwrap();
    assert!(text_output(&deleted).contains("deleted"));
    let created = run("one", "printf recreated > seen.txt").await.unwrap();
    assert!(text_output(&created).contains("created"));
    let failed = run("one", "printf failed > seen.txt; exit 7")
        .await
        .unwrap();
    assert_eq!(failed.is_error, Some(true));
    assert!(text_output(&failed).contains("Command exited with code 7"));
    assert!(text_output(&failed).contains("seen.txt"));
}

#[cfg(unix)]
#[tokio::test]
async fn denied_paths_do_not_exhaust_sampling_budget() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let state = Arc::new(ReadStateRegistry::new());
    let scope = state.scope("one");
    for index in 0..33 {
        let path = root.join(format!("{index:02}.txt"));
        std::fs::write(&path, "before").unwrap();
        assert!(scope.record_full_read(&path).is_some());
    }
    let ctx = TestContext::new(root);
    let shell = create_bash_tool_definition(
        root.to_string_lossy(),
        Some(BashToolOptions {
            sandbox: Some(Arc::new(SandboxManager::new(
                SandboxPolicy::danger_full_access(),
                root,
            ))),
            read_changes: Some((
                state,
                Arc::new(|path| path.file_name().is_some_and(|name| name == "32.txt")),
            )),
            ..Default::default()
        }),
    );
    let result = with_read_scope(
        "one",
        execute(&shell, json!({"command":"printf after > 32.txt"}), &ctx),
    )
    .await
    .unwrap();
    let text = text_output(&result);
    assert!(text.contains("32.txt"));
    assert!(text.contains("comparison was incomplete"));
    assert!(!text.contains("00.txt"));
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_interrupts_wait_for_a_blocked_permission_check() {
    use crate::search_shell_test_support::execute_with_signal;
    use std::sync::Mutex;
    use tokio_util::sync::CancellationToken;
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let path = root.join("seen.txt");
    std::fs::write(&path, "before").unwrap();
    let state = Arc::new(ReadStateRegistry::new());
    assert!(state.scope("one").record_full_read(&path).is_some());
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let started = Mutex::new(Some(started_tx));
    let release = Mutex::new(release_rx);
    let filter = Arc::new(move |_: &std::path::Path| {
        if let Some(tx) = started.lock().unwrap().take() {
            tx.send(()).unwrap();
            release.lock().unwrap().recv().unwrap();
        }
        true
    });
    let shell = create_bash_tool_definition(
        root.to_string_lossy(),
        Some(BashToolOptions {
            sandbox: Some(Arc::new(SandboxManager::new(
                SandboxPolicy::danger_full_access(),
                root,
            ))),
            read_changes: Some((state, filter)),
            ..Default::default()
        }),
    );
    let ctx = TestContext::new(root);
    let signal = CancellationToken::new();
    let run = with_read_scope(
        "one",
        execute_with_signal(
            &shell,
            json!({"command":"printf ran > marker"}),
            &signal,
            &ctx,
        ),
    );
    let cancel = async {
        started_rx.await.unwrap();
        signal.cancel();
        release_tx.send(()).unwrap();
    };
    let (result, ()) = tokio::join!(run, cancel);
    assert!(result.is_err());
    assert!(!root.join("marker").exists());
}
