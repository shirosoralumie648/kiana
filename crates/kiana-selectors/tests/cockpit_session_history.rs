use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kiana_config::keybindings::KeybindingsManager;
use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_selectors::components::session_selector::{
    SessionSelectorComponent, SessionSelectorOptions, SessionsLoader,
};
use kiana_session_core::SessionInfo;
use kiana_tui::tui::Component;

fn session(path: String, name: Option<&str>, first_message: &str) -> SessionInfo {
    SessionInfo {
        id: path.clone(),
        path,
        cwd: "/separate-workspace".into(),
        name: name.map(str::to_owned),
        parent_session_path: None,
        created: 1.0,
        modified: 1.0,
        message_count: 1,
        first_message: first_message.into(),
        all_messages_text: first_message.into(),
    }
}

fn loader(sessions: Vec<SessionInfo>) -> SessionsLoader {
    Arc::new(move |_, _| {
        let sessions = sessions.clone();
        Box::pin(async move { Ok(sessions) })
    })
}

async fn expect(selector: &mut SessionSelectorComponent, text: &str) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let rendered = selector.render(100).join("\n");
            if rendered.contains(text) {
                return rendered;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {text:?}: {}", selector.render(100).join("\n")))
}

#[tokio::test]
async fn session_browser_preserves_search_scope_path_sort_and_custom_preview() {
    let directory =
        tempfile::tempdir().expect("create a directory for the session preview transcript");
    let path = directory.path().join("second.jsonl");
    write_atomic(
        &path,
        r#"{"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"中文预览内容"}]}}"#.as_bytes(),
        AtomicWriteMode::Private,
    )
    .expect("write the assistant message used in the Chinese preview");
    let path = path.to_string_lossy().into_owned();
    let current = loader(vec![
        session("first.jsonl".into(), None, "First transcript"),
        session(path.clone(), Some("Named session"), "Second transcript"),
    ]);
    let all = loader(vec![session(
        "other.jsonl".into(),
        Some("Elsewhere"),
        "All sessions",
    )]);
    let chosen_path = Rc::new(RefCell::new(String::new()));
    let selected = Rc::clone(&chosen_path);
    let keys = KeybindingsManager::new(
        [("app.session.preview".to_owned(), "f6".into())]
            .into_iter()
            .collect(),
        None,
    );
    let mut view = SessionSelectorComponent::new(
        current,
        all,
        Box::new(move |path| *selected.borrow_mut() = path.to_owned()),
        Box::new(|| {}),
        Box::new(|| {}),
        Arc::new(|| {}),
        SessionSelectorOptions {
            keybindings: Some(keys),
            ..Default::default()
        },
        None,
    );

    let initial = expect(&mut view, "First transcript").await;
    assert!(initial.contains("Threaded"));
    view.handle_input("\x13");
    assert!(
        expect(&mut view, "Recent")
            .await
            .contains("First transcript")
    );
    view.handle_input("\x13");
    expect(&mut view, "Relevance").await;
    view.handle_input("\x0e");
    assert!(
        !expect(&mut view, "Named only")
            .await
            .contains("First transcript")
    );
    view.handle_input("\x10");
    expect(&mut view, "second.jsonl").await;
    view.handle_input("\x1b[17~");
    expect(&mut view, "中文预览内容").await;
    view.handle_input("\x1b[C");
    view.handle_input("\t");
    assert!(
        expect(&mut view, "Elsewhere")
            .await
            .contains("All sessions")
    );
    view.handle_input("\t");
    expect(&mut view, "Named session").await;
    for character in "\"Second transcript\"".chars() {
        view.handle_input(&character.to_string());
    }
    expect(&mut view, "Named session").await;
    view.handle_input("\r");
    assert_eq!(*chosen_path.borrow(), path);
}

#[tokio::test]
async fn session_browser_renames_and_guards_delete_confirmation() {
    let directory =
        tempfile::tempdir().expect("create a directory for the session deletion checks");
    let active = directory.path().join("active.jsonl");
    let candidate = directory.path().join("candidate.jsonl");
    write_atomic(&active, b"", AtomicWriteMode::Private)
        .expect("create the active session protected from deletion");
    write_atomic(&candidate, b"", AtomicWriteMode::Private)
        .expect("create the candidate session for deletion and rename");
    let active_path = active.to_string_lossy().into_owned();
    let candidate_path = candidate.to_string_lossy().into_owned();
    let sessions = loader(vec![
        session(active_path.clone(), None, "Active transcript"),
        session(candidate_path.clone(), None, "Candidate transcript"),
    ]);
    let renamed = Rc::new(RefCell::new(None));
    let recorded = Rc::clone(&renamed);
    let cancelled = Rc::new(RefCell::new(false));
    let recorded_cancel = Rc::clone(&cancelled);
    let mut view = SessionSelectorComponent::new(
        sessions.clone(),
        sessions,
        Box::new(|_| panic!("no selection expected")),
        Box::new(move || *recorded_cancel.borrow_mut() = true),
        Box::new(|| {}),
        Arc::new(|| {}),
        SessionSelectorOptions {
            rename_session: Some(Box::new(move |path, name| {
                *recorded.borrow_mut() = Some((path.to_owned(), name.to_owned()));
            })),
            keybindings: Some(KeybindingsManager::new(Default::default(), None)),
            ..Default::default()
        },
        Some(active_path),
    );

    expect(&mut view, "Active transcript").await;
    view.handle_input("\x04");
    expect(&mut view, "Cannot delete the currently active session").await;
    view.handle_input("\x1b[B");
    view.handle_input("\x04");
    expect(&mut view, "Delete session?").await;
    view.handle_input("\x1b");
    assert!(candidate.exists());
    view.handle_input("\x12");
    expect(&mut view, "Rename Session").await;
    view.handle_input("中文");
    view.handle_input("\r");
    assert_eq!(*renamed.borrow(), Some((candidate_path, "中文".into())));
    view.handle_input("\x1b");
    assert!(*cancelled.borrow());
}

#[tokio::test]
async fn threaded_sessions_order_by_latest_activity_in_each_branch() {
    let mut root = session("root.jsonl".into(), Some("Old parent"), "Root transcript");
    root.modified = 1.0;
    let mut middle = session(
        "middle.jsonl".into(),
        Some("Other branch"),
        "Other transcript",
    );
    middle.modified = 4.0;
    let mut child = session(
        "child.jsonl".into(),
        Some("Recent child"),
        "Child transcript",
    );
    child.parent_session_path = Some(root.path.clone());
    child.modified = 8.0;
    let sessions = loader(vec![child, middle, root]);
    let mut view = SessionSelectorComponent::new(
        sessions.clone(),
        sessions,
        Box::new(|_| {}),
        Box::new(|| {}),
        Box::new(|| {}),
        Arc::new(|| {}),
        SessionSelectorOptions {
            keybindings: Some(KeybindingsManager::new(Default::default(), None)),
            ..Default::default()
        },
        None,
    );

    let tree = expect(&mut view, "Recent child").await;
    let root_position = tree
        .find("Old parent")
        .expect("the threaded view should show the parent session");
    let child_position = tree
        .find("└ Recent child")
        .expect("the recent child should appear with a branch marker");
    let other_position = tree
        .find("Other branch")
        .expect("the threaded view should include the unrelated branch");
    assert!(root_position < child_position && child_position < other_position);
    view.handle_input("\x13");
    let recent = expect(&mut view, "Other branch").await;
    assert!(
        recent
            .find("Recent child")
            .expect("the recent view should include the child session")
            < recent
                .find("Old parent")
                .expect("the recent view should include the older parent")
    );
}

#[tokio::test]
async fn switching_scope_cancels_a_pending_scan_and_ignores_its_progress() {
    let (observed, signal) = tokio::sync::oneshot::channel();
    let observed = Arc::new(std::sync::Mutex::new(Some(observed)));
    let blocking: SessionsLoader = Arc::new(move |callback, signal| {
        let observed = Arc::clone(&observed);
        Box::pin(async move {
            let signal = signal.expect("scope has cancellation");
            observed
                .lock()
                .expect("the scan observer mutex should be unpoisoned")
                .take()
                .expect("only the first scan should take the cancellation signal sender")
                .send(signal.clone())
                .expect("the test should still be waiting for the scan cancellation signal");
            signal.cancelled().await;
            callback.expect("the cancelled scan needs a progress callback to report stale results")(
                1,
                1,
                Some(vec![session("stale.jsonl".into(), Some("Stale"), "Stale")]),
            );
            Ok(Vec::new())
        })
    });
    let all = loader(vec![session(
        "current.jsonl".into(),
        Some("Other scope"),
        "Fresh transcript",
    )]);
    let mut view = SessionSelectorComponent::new(
        blocking,
        all,
        Box::new(|_| {}),
        Box::new(|| {}),
        Box::new(|| {}),
        Arc::new(|| {}),
        SessionSelectorOptions {
            keybindings: Some(KeybindingsManager::new(Default::default(), None)),
            ..Default::default()
        },
        None,
    );

    let signal = tokio::time::timeout(Duration::from_secs(5), signal)
        .await
        .expect("the initial scan should start within five seconds")
        .expect("the loader should send its cancellation signal before dropping the sender");
    view.handle_input("\t");
    assert!(signal.is_aborted());
    assert!(!expect(&mut view, "Other scope").await.contains("Stale"));
}
