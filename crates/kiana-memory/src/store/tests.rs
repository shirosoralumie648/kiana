use std::fs;
use std::path::PathBuf;

use crate::config::{MemoryConfig, MemoryScope, ScopePaths};
use crate::entry::{MemoryEntryDraft, MemoryType};
use crate::error::{MemoryError, io_error};

use super::{MemoryStore, WriteBatch, atomic_write};

fn temp_store() -> (tempfile::TempDir, MemoryStore) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path().join("memory"));
    let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
    (dir, store)
}

#[test]
fn atomic_write_leaves_no_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.md");
    atomic_write(&path, b"hello").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"hello");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn failed_index_switch_restores_every_topic() {
    let (_dir, store) = temp_store();
    let entry = |id, body| MemoryEntryDraft::new(id, "description", MemoryType::User, body);
    store
        .apply_batch(
            &WriteBatch::new()
                .add(entry("old", "original"))
                .add(entry("deleted", "keep")),
        )
        .unwrap();
    let audit = fs::read(&store.paths.audit_path).ok();
    let index = fs::read(&store.paths.index_path).unwrap();
    let old = fs::read(store.paths.entry_path("old")).unwrap();
    let deleted = fs::read(store.paths.entry_path("deleted")).unwrap();
    let batch = WriteBatch::new()
        .replace("old", entry("old", "updated"))
        .remove("deleted")
        .add(entry("new", "new body"));
    store
        .apply_batch_with_index_writer(&batch, |path, _| {
            assert_ne!(fs::read(store.paths.entry_path("old")).unwrap(), old);
            Err(io_error(
                path,
                std::io::Error::other("injected index failure"),
            ))
        })
        .unwrap_err();
    let reopened = MemoryStore::open(store.paths.clone(), store.config.clone()).unwrap();
    assert_eq!(fs::read(&reopened.paths.audit_path).ok(), audit);
    assert_eq!(fs::read(&reopened.paths.index_path).unwrap(), index);
    assert_eq!(fs::read(reopened.paths.entry_path("old")).unwrap(), old);
    assert_eq!(
        fs::read(reopened.paths.entry_path("deleted")).unwrap(),
        deleted
    );
    assert!(!reopened.paths.entry_path("new").exists());
    assert!(!reopened.paths.tombstone_path.exists());
}

#[test]
fn batch_failure_leaves_store_unchanged() {
    let (_dir, store) = temp_store();
    let report = store
        .apply_batch(&WriteBatch::new().add(MemoryEntryDraft::new(
            "ok",
            "fine",
            MemoryType::User,
            "body",
        )))
        .unwrap();
    assert_eq!(report.applied.len(), 1);
    let before = store.load_snapshot().unwrap();
    let before_bytes = fs::read(&store.paths().index_path).unwrap();
    let bad = store.apply_batch(
        &WriteBatch::new()
            .add(MemoryEntryDraft::new(
                "new",
                "fine",
                MemoryType::User,
                "body",
            ))
            .add(MemoryEntryDraft::new(
                "bad",
                "fine",
                MemoryType::Feedback,
                "no why",
            )),
    );
    assert!(bad.is_err());
    let after = store.load_snapshot().unwrap();
    assert_eq!(before.revision, after.revision);
    assert_eq!(before_bytes, fs::read(&store.paths().index_path).unwrap());
    assert!(store.read_entry("new").is_err());
}

#[test]
fn corrupt_index_is_backed_up_and_refused() {
    let (_dir, store) = temp_store();
    fs::write(&store.paths().index_path, b"not an index").unwrap();
    let error = store
        .apply_batch(&WriteBatch::new().add(MemoryEntryDraft::new("x", "d", MemoryType::User, "b")))
        .unwrap_err();
    assert!(matches!(error, MemoryError::CorruptIndex { .. }));
    let backup = PathBuf::from(format!("{}.bak", store.paths().index_path.display()));
    assert_eq!(fs::read(&backup).unwrap(), b"not an index");
    assert_eq!(
        fs::read(&store.paths().index_path).unwrap(),
        b"not an index"
    );
}
