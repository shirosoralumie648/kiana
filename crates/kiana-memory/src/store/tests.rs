use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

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
            assert!(!store.paths.entry_path("deleted").exists());
            assert!(!store.paths.tombstone_path.exists());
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
fn readers_wait_until_topics_index_and_tombstones_are_committed() {
    let (_dir, store) = temp_store();
    let draft = |id| MemoryEntryDraft::new(id, "description", MemoryType::User, "body");
    store
        .apply_batch(&WriteBatch::new().add(draft("old")))
        .unwrap();
    let batch = WriteBatch::new().remove("old").add(draft("new"));
    let (topics_written, wait_for_topics) = mpsc::channel();
    let (continue_commit, wait_for_commit) = mpsc::channel();
    let (reader_done, wait_for_reader) = mpsc::channel();
    std::thread::scope(|scope| {
        let store = &store;
        let writer = scope.spawn(move || {
            store.apply_batch_with_index_writer(&batch, move |path, bytes| {
                assert!(!store.paths.entry_path("old").exists());
                assert!(store.paths.entry_path("new").is_file());
                assert!(!store.paths.tombstone_path.exists());
                topics_written.send(()).unwrap();
                wait_for_commit.recv().unwrap();
                atomic_write(path, bytes)?;
                assert!(!store.paths.tombstone_path.exists());
                Ok(())
            })
        });
        wait_for_topics.recv().unwrap();
        let reader = scope.spawn(move || {
            let single = store.read_entry("new").unwrap();
            let listed = store.list_entries().unwrap();
            let snapshot = store.load_snapshot().unwrap();
            let tombstones = fs::read_to_string(&store.paths.tombstone_path).unwrap();
            reader_done
                .send((single, listed, snapshot, tombstones))
                .unwrap();
        });
        let during_commit = wait_for_reader.recv_timeout(Duration::from_millis(50));
        continue_commit.send(()).unwrap();
        assert!(matches!(
            during_commit,
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(writer.join().unwrap().unwrap().revision, 2);
        reader.join().unwrap();
        let (single, listed, snapshot, tombstones) = wait_for_reader.recv().unwrap();
        assert_eq!(single.id, "new");
        assert_eq!(listed, [single]);
        assert_eq!(snapshot.revision, 2);
        assert!(tombstones.contains("\"entry_id\":\"old\""));
    });
}

#[test]
fn a_legacy_read_only_store_is_read_without_creating_a_lock_file() {
    let (_dir, writable) = temp_store();
    let paths = writable.paths().clone();
    writable
        .apply_batch(&WriteBatch::new().add(MemoryEntryDraft::new(
            "original",
            "description",
            MemoryType::User,
            "body",
        )))
        .unwrap();
    fs::remove_file(&paths.lock_path).unwrap();
    let read_only = MemoryStore::open_existing(
        paths.clone(),
        MemoryConfig {
            read_only: true,
            ..MemoryConfig::default()
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(read_only.list_entries().unwrap().len(), 1);
    assert_eq!(read_only.read_entry("original").unwrap().body, "body");
    assert_eq!(read_only.load_snapshot().unwrap().revision, 1);
    assert!(!paths.lock_path.exists());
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
