use super::super::{
    snapshot::Item,
    source::{Policy, Source},
};
use super::*;
use kiana_tools::definition::archive::OutputArchive;
use serde_json::json;
use std::{collections::BTreeMap, fs, path::PathBuf, sync::Arc};

const CREATED: &str = "2026-12-02T01:02:03Z";
const ORIGINAL: &str = "original-session";
const RESTORED: &str = "restored-session";
const SECRET: &str = "sk-test0123456789ABCDEF";
const MARKER: &str = "ARCHIVE_BODY_UNIQUE";

struct Fixture {
    _temp: tempfile::TempDir,
    agent: PathBuf,
    cwd: PathBuf,
    session_path: PathBuf,
    uri: String,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let agent = temp.path().join("source-agent");
        let cwd = temp.path().join("source-project");
        fs::create_dir_all(&agent).unwrap();
        fs::create_dir_all(&cwd).unwrap();
        let bucket = PathBuf::from(
            kiana_session_core::session_manager::get_default_session_dir_path(
                cwd.to_str().unwrap(),
                agent.to_str().unwrap(),
            ),
        );
        fs::create_dir_all(&bucket).unwrap();
        let scope = scope_id(ORIGINAL, cwd.to_str().unwrap(), Some(7), Some("work-a"));
        let id = format!("{scope}-0123456789abcdef0123456789abcdef");
        let store = ArtifactStore::new(&bucket, ORIGINAL).unwrap();
        let handle = store
            .save_with_id(&id, "bash", &format!("{MARKER}\n{SECRET}\nlast line\n"))
            .unwrap();
        let uri = handle.uri();
        let rows = [
            json!({"type":"session", "id":ORIGINAL, "timestamp":CREATED, "cwd":cwd}),
            json!({"type":"custom", "customType":"kiana.work.focus", "id":"focus", "parentId":null,
                "timestamp":CREATED, "data":{"workId":7,"workUid":"work-a"}}),
            json!({"type":"message", "id":"u", "parentId":"focus", "timestamp":CREATED,
                "message":{"role":"user","content":"read the output"}}),
            json!({"type":"message", "id":"a", "parentId":"u", "timestamp":CREATED,
                "message":{"role":"assistant","content":[{"type":"toolCall","id":"call1",
                    "name":"bash","arguments":{"command":"example"}}]}}),
            json!({"type":"message", "id":"r", "parentId":"a", "timestamp":CREATED,
                "message":{"role":"toolResult","toolCallId":"call1","toolName":"bash",
                    "content":[{"type":"text","text":format!("stored at {uri}\n{SECRET}")}]}}),
        ];
        let session_path = bucket.join("original.jsonl");
        let mut journal = rows
            .iter()
            .map(|r| kiana_json::stringify_native(r))
            .collect::<Vec<_>>()
            .join("\n");
        journal.push('\n');
        fs::write(&session_path, journal).unwrap();
        Self {
            _temp: temp,
            agent,
            cwd,
            session_path,
            uri,
        }
    }

    fn read(&self, policy: &Policy) -> Vec<u8> {
        let source = Source::Session {
            path: self.session_path.clone(),
            roots: BTreeMap::new(),
            selected: false,
        };
        source
            .read(&self.agent, policy)
            .unwrap()
            .expect("eligible session")
            .1
    }
}

#[test]
fn archive_export_requires_explicit_full_and_artifact_scope() {
    let f = Fixture::new();
    for policy in [
        Policy::default(),
        serde_json::from_value(json!({"scope":"sessionsAndArtifacts","content":"text"})).unwrap(),
        serde_json::from_value(json!({"scope":"sessions","content":"full"})).unwrap(),
    ] {
        let bytes = f.read(&policy);
        Item::decode(&bytes).unwrap();
        assert!(!bytes.contains(&0x1e), "no archive section for this policy");
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(!text.contains(MARKER));
        assert!(!text.contains(SECRET));
    }
    let full: Policy =
        serde_json::from_value(json!({"scope":"sessionsAndArtifacts","content":"full"})).unwrap();
    let bytes = f.read(&full);
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(bytes.contains(&0x1e));
    assert!(text.contains(MARKER));
    assert!(text.contains(&f.uri));
    assert!(!text.contains(SECRET));
}

#[test]
fn restored_archive_keeps_uri_scoped_to_original_work_and_refuses_overwrite() {
    let f = Fixture::new();
    let full: Policy =
        serde_json::from_value(json!({"scope":"sessionsAndArtifacts","content":"full"})).unwrap();
    let bytes = f.read(&full);
    let (item, body) = Item::decode(&bytes).unwrap();
    match item {
        Item::Session { id, created, .. } => {
            assert_eq!(id, ORIGINAL);
            assert_eq!(created, CREATED);
        }
        _ => panic!("expected session"),
    }
    let target = tempfile::tempdir().unwrap();
    let cwd = target.path().join("different-project");
    let bucket = target.path().join("destination-bucket");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&bucket).unwrap();
    assert_ne!(cwd, f.cwd);
    let path = bucket.join("restored.jsonl");
    restore(&path, RESTORED, CREATED, &cwd, body).unwrap();
    let journal = fs::read_to_string(&path).unwrap();
    assert!(journal.contains(&f.uri));
    assert!(!journal.contains(SECRET));
    let header: serde_json::Value = serde_json::from_str(journal.lines().next().unwrap()).unwrap();
    assert_eq!(header["id"], RESTORED);
    assert_eq!(header["cwd"], cwd.to_str().unwrap());
    let store = Arc::new(ArtifactStore::new(&bucket, RESTORED).unwrap());
    let scope = scope_id(RESTORED, cwd.to_str().unwrap(), Some(7), Some("work-a"));
    let archive = OutputArchive::new(store.clone(), scope, 100);
    let page = archive.page(&f.uri, 1, 10, 4096).unwrap();
    assert!(page.text.contains(MARKER));
    assert!(page.text.contains("last line"));
    assert!(!page.text.contains(SECRET));
    let other = OutputArchive::new(
        store,
        scope_id(RESTORED, cwd.to_str().unwrap(), Some(8), Some("work-b")),
        100,
    );
    assert!(other.page(&f.uri, 1, 10, 4096).is_err());
    // Re-exporting a restored session may not depend on recovering executable
    // focus markers from the source machine.
    let head = json!({"id": RESTORED, "cwd":cwd});
    let mut again = Vec::new();
    append(target.path(), &path, &head, journal.as_bytes(), &mut again).unwrap();
    let reexported = std::str::from_utf8(&again).unwrap();
    assert!(reexported.contains(MARKER));
    assert!(reexported.contains(f.uri.trim_start_matches(ARTIFACT_SCHEME)));
    assert!(!reexported.contains(SECRET));
    let before = fs::read(&path).unwrap();
    assert!(restore(&path, RESTORED, CREATED, &cwd, body).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(archive.page(&f.uri, 1, 10, 4096).unwrap().text, page.text);
    // A conflicting journal is also preserved when the target has no artifact directory yet.
    let occupied = bucket.join("occupied.jsonl");
    fs::write(&occupied, b"keep existing journal").unwrap();
    assert!(restore(&occupied, "another-session", CREATED, &cwd, body).is_err());
    assert_eq!(fs::read(&occupied).unwrap(), b"keep existing journal");
    assert!(!bucket.join("another-session").exists());
}
