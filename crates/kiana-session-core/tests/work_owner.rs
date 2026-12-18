//! Session identity and migration at the boundary between JSONL and durable Work.

use kiana_session_core::session_manager::{
    NewSessionOptions, SessionManager, get_default_session_dir_path,
};
use std::fs;

#[test]
fn empty_named_work_owners_survive_reopen_and_cwd_directory_collisions() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().to_str().unwrap();
    let a = format!("{base}/a-b");
    let b = format!("{base}/a/b");
    let shared = get_default_session_dir_path(&a, base);
    assert_eq!(shared, get_default_session_dir_path(&b, base));
    let create = |cwd: &str| {
        fs::create_dir_all(cwd).unwrap();
        let mut session = SessionManager::create(
            cwd,
            Some(&shared),
            Some(NewSessionOptions {
                id: Some("daily".into()),
                parent_session: None,
            }),
        )
        .unwrap();
        let path = session.get_session_file().unwrap().to_owned();
        assert!(!std::path::Path::new(&path).exists());
        session.persist_work_owner().unwrap();
        session.persist_work_owner().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
        let header = session.get_header_json();
        assert!(header["workStorageId"].is_string());
        (path, header)
    };
    let first = create(&a);
    std::thread::sleep(std::time::Duration::from_millis(15));
    let second = create(&b);
    assert_ne!(first.1["workStorageId"], second.1["workStorageId"]);
    for (cwd, (path, header)) in [(&a, first), (&b, second)] {
        let session = SessionManager::continue_recent(cwd, Some(&shared)).unwrap();
        assert_eq!(session.get_session_file(), Some(path.as_str()));
        // The JS-compatible serializer emits both 3.0 and 3 as JSON number 3.
        // Compare the full wire header, including cwd and workStorageId.
        assert_eq!(
            kiana_json::js_object::stringify(&session.get_header_json()),
            kiana_json::js_object::stringify(&header)
        );
    }
}

#[test]
fn fork_migrates_missing_message_ids_before_upgrading_the_header() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.jsonl");
    let contents = r#"{"type":"session","version":1,"id":"old","timestamp":"2025-01-01T00:00:00Z","cwd":"/tmp"}
{"type":"message","timestamp":"2025-01-01T00:00:01Z","message":{"role":"user","content":"one","timestamp":1}}
{"type":"message","timestamp":"2025-01-01T00:00:02Z","message":{"role":"user","content":"two","timestamp":2}}
"#;
    fs::write(&source, contents).unwrap();
    let cwd = temp.path().to_str().unwrap();
    let fork = SessionManager::fork_from(source.to_str().unwrap(), cwd, Some(cwd), None).unwrap();
    assert_eq!(fork.get_branch(None).len(), 2);
    assert_eq!(fs::read_to_string(source).unwrap(), contents);
    let fork = SessionManager::open(fork.get_session_file().unwrap(), Some(cwd), None).unwrap();
    assert_eq!(fork.get_branch(None).len(), 2);
}

#[test]
fn replacing_a_named_session_with_another_owner_rejects_writes() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let mut session = SessionManager::create(
        cwd,
        Some(cwd),
        Some(NewSessionOptions {
            id: Some("daily".into()),
            parent_session: None,
        }),
    )
    .unwrap();
    session.persist_work_owner().unwrap();
    let file = session.get_session_file().unwrap().to_owned();
    let mut other = session.get_header_json();
    other["workStorageId"] = "different owner".into();
    let replaced = format!("{other}\n");
    fs::write(&file, &replaced).unwrap();
    let error = session.append_custom_entry("test", None).unwrap_err();
    assert!(
        error.to_string().contains("Work storage identity changed"),
        "{error}"
    );
    assert_eq!(fs::read_to_string(file).unwrap(), replaced);
}
