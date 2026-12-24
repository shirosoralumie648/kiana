use crate::ops_support;

use std::fs;
use std::path::PathBuf;

use kiana_session_core::work_protocol::envelope::EventEnvelope;
use ops_support::{Workspace, code};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn old_log(w: &Workspace) -> PathBuf {
    let path = w.agent.join("host-events/session.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        concat!(
            r#"{"v":1,"seq":41,"type":"message","payload":{"text":"hello"}}"#,
            "\n",
            r#"{"v":1,"seq":42,"type":"approval.granted","payload":{"id":"old"}}"#,
            "\n",
        ),
    )
    .unwrap();
    path
}

fn migrate(w: &Workspace) {
    code(
        &w.run(&["protocol", "migrate", "--dir", w.agent.to_str().unwrap()]),
        0,
    );
}

#[test]
fn protocol_migration_roundtrip() {
    let w = Workspace::new();
    let old = old_log(&w);
    let original = fs::read(&old).unwrap();
    code(&w.run(&["protocol", "migrate", "--dry-run"]), 0);
    assert!(!w.agent.join("host-events-v3").exists());
    assert!(!w.agent.join("migration-v3.json").exists());
    migrate(&w);
    let output = fs::read_to_string(w.agent.join("host-events-v3/session.jsonl")).unwrap();
    let events: Vec<EventEnvelope> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 2);
    for (index, event) in events.iter().enumerate() {
        event.validate().unwrap();
        assert_eq!(event.seq, 43 + index as u64);
        assert_eq!(event.event_type, "legacy.timeline");
        assert_eq!(event.payload["incomplete"], true);
        assert_eq!(event.payload["migrated_from"], "v1");
        let old: Value =
            serde_json::from_slice(original.split(|byte| *byte == b'\n').nth(index).unwrap())
                .unwrap();
        assert_eq!(event.payload["event"], old);
    }
    let marker: Value =
        serde_json::from_slice(&fs::read(w.agent.join("migration-v3.json")).unwrap()).unwrap();
    assert_eq!(marker["schema_from"], 1);
    assert_eq!(marker["schema_to"], 3);
    assert_eq!(marker["counts"]["events"], 2);
    assert_eq!(marker["inputs"][0]["path"], "host-events/session.jsonl");
    assert_eq!(marker["inputs"][0]["last_seq"], 42);
    let digest: String = Sha256::digest(&original)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(marker["inputs"][0]["sha256"], digest);
    assert_eq!(fs::read(old).unwrap(), original);
}

#[test]
fn protocol_migration_rollback_sha256() {
    let w = Workspace::new();
    let old = old_log(&w);
    let original = Sha256::digest(fs::read(&old).unwrap());
    fs::write(w.agent.join("settings.json"), b"keep this file").unwrap();
    migrate(&w);
    let dry = w.run(&["protocol", "migrate", "--rollback", "--dry-run"]);
    code(&dry, 0);
    assert!(String::from_utf8_lossy(&dry.stdout).contains("host-events-v3"));
    assert!(w.agent.join("migration-v3.json").exists());
    code(&w.run(&["protocol", "migrate", "--rollback"]), 0);
    assert!(!w.agent.join("host-events-v3").exists());
    assert!(!w.agent.join("migration-v3.json").exists());
    assert_eq!(Sha256::digest(fs::read(old).unwrap()), original);
    assert_eq!(
        fs::read(w.agent.join("settings.json")).unwrap(),
        b"keep this file"
    );
}

#[test]
fn protocol_migration_idempotent() {
    let w = Workspace::new();
    old_log(&w);
    migrate(&w);
    let paths = [
        w.agent.join("migration-v3.json"),
        w.agent.join("host-events-v3/session.jsonl"),
    ];
    let before = paths.each_ref().map(|path| {
        (
            fs::read(path).unwrap(),
            fs::metadata(path).unwrap().modified().unwrap(),
        )
    });
    migrate(&w);
    assert_eq!(
        paths.each_ref().map(|path| (
            fs::read(path).unwrap(),
            fs::metadata(path).unwrap().modified().unwrap()
        )),
        before
    );
}

#[test]
fn protocol_migration_input_tampered() {
    let w = Workspace::new();
    let old = old_log(&w);
    migrate(&w);
    let migrated = w.agent.join("host-events-v3/session.jsonl");
    let before = fs::read(&migrated).unwrap();
    let mut edited = fs::read(&old).unwrap();
    edited.extend(b"\n");
    fs::write(&old, &edited).unwrap();
    let retry = w.run(&["protocol", "migrate"]);
    code(&retry, 1);
    assert!(String::from_utf8_lossy(&retry.stderr).contains("differ from migration-v3.json"));
    assert_eq!(fs::read(migrated).unwrap(), before);
    assert_eq!(fs::read(old).unwrap(), edited);
}
