use kiana_session_core::session_manager::{
    SessionEntry, SessionManager, diagnose_session_dir, diagnose_session_file,
};

const HEADER: &str = r#"{"type":"session","id":"cycles","version":3,"cwd":"/tmp"}"#;

fn assert_parent_cycle(lines: &[&str], expected_branch: &[&str], expected_cycle: &[&str]) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("cycle.jsonl");
    let content = format!("{HEADER}\n{}\n", lines.join("\n"));
    std::fs::write(&path, &content).unwrap();
    let path_str = path.to_str().unwrap();

    let diagnosis = diagnose_session_file(path_str).unwrap();
    assert!(diagnosis.health.is_loadable());
    assert_eq!(diagnosis.parent_cycles, [expected_cycle]);
    let report = diagnose_session_dir(directory.path().to_str().unwrap()).unwrap();
    assert_eq!(report.files, [diagnosis]);
    assert_eq!(report.parent_cycle_file_count(), 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), content);

    let manager = SessionManager::open(path_str, None, None).unwrap();
    assert_eq!(
        manager
            .get_branch(None)
            .iter()
            .map(SessionEntry::id)
            .collect::<Vec<_>>(),
        expected_branch
    );
    assert_eq!(
        manager
            .get_branch_json(None)
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        expected_branch
    );
    assert_eq!(
        manager
            .build_session_projection()
            .entries
            .iter()
            .map(|projected| projected.source_entry.id())
            .collect::<Vec<_>>(),
        expected_branch
    );
    assert_eq!(manager.last_prompt_tokens(), 0);
}

#[test]
fn self_parent_truncates_all_branch_walks_and_is_diagnosed() {
    assert_parent_cycle(
        &[r#"{"type":"custom","id":"self","parentId":"self"}"#],
        &["self"],
        &["self"],
    );
}

#[test]
fn two_node_cycle_is_reported_once_and_branch_keeps_its_tail() {
    assert_parent_cycle(
        &[
            r#"{"type":"custom","id":"a","parentId":"b"}"#,
            r#"{"type":"custom","id":"b","parentId":"a"}"#,
            r#"{"type":"custom","id":"other","parentId":"a"}"#,
            r#"{"type":"custom","id":"leaf","parentId":"b"}"#,
        ],
        &["a", "b", "leaf"],
        &["a", "b"],
    );
}
