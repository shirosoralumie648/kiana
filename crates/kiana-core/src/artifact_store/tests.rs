use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::{ArtifactError, ArtifactGcPolicy, ArtifactStore};

fn age(path: &Path, duration: Duration) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - duration)
        .unwrap();
}

#[test]
fn separate_instances_reserve_distinct_ids_under_the_same_session() {
    let base = tempfile::tempdir().unwrap();
    let first = ArtifactStore::new(base.path(), "shared").unwrap();
    let second = ArtifactStore::new(base.path(), "shared").unwrap();
    let one = first.save("bash", "one").unwrap();
    let two = second.save("grep", "two").unwrap();
    let three = first.save("read", "three").unwrap();
    assert_eq!(
        [one.id.as_str(), two.id.as_str(), three.id.as_str()],
        ["1", "2", "3"]
    );
    assert_eq!(first.read(&two.id).unwrap(), "two");
    assert_eq!(second.read(&three.id).unwrap(), "three");

    let recovered = second.save_with_id("100", "bash", "recovered").unwrap();
    assert!(first.save_with_id("100", "bash", "replacement").is_err());
    assert!(first.save_with_id("100", "read", "collision").is_err());
    assert!(first.save_with_id("00000100", "read", "collision").is_err());
    assert_eq!(first.read(&recovered.id).unwrap(), "recovered");
    fs::write(first.root().join("00000100.read.log"), "ambiguous").unwrap();
    assert!(first.read("100").is_err());
    assert!(first.remove("100").is_err());
    assert!(recovered.path.exists());
    assert_eq!(first.save("bash", "after recovery").unwrap().id, "101");
}

#[test]
fn gc_expires_legacy_stores_and_evicts_oldest_to_meet_the_byte_target() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let legacy = base.join("legacy");
    fs::create_dir(&legacy).unwrap();
    let expired_artifact = legacy.join("00000001.bash.log");
    fs::write(&expired_artifact, b"old").unwrap();
    age(&expired_artifact, Duration::from_secs(600));

    let older = ArtifactStore::new(base, "older").unwrap();
    let old = older.save("bash", "older").unwrap();
    age(&old.path, Duration::from_secs(30));
    let recent = ArtifactStore::new(base, "recent").unwrap();
    let new = recent.save("bash", "recent").unwrap();
    let unrelated = base.join("unrelated");
    fs::create_dir(&unrelated).unwrap();
    fs::write(unrelated.join("server.runtime.log"), "preserve this").unwrap();
    fs::write(base.join("session.jsonl"), "preserve this too").unwrap();

    let policy = ArtifactGcPolicy {
        ttl: Some(Duration::from_secs(300)),
        ..ArtifactGcPolicy::default()
    };
    let report = ArtifactStore::garbage_collect(base, &policy).unwrap();
    assert_eq!(report.removed_directories, 1);
    assert_eq!(report.bytes_removed, 3);
    assert_eq!(report.bytes_retained, old.bytes + new.bytes);
    assert!(!legacy.exists());
    assert!(old.path.exists());

    let policy = ArtifactGcPolicy {
        max_bytes: Some(new.bytes),
        ..policy
    };
    let report = ArtifactStore::garbage_collect(base, &policy).unwrap();
    assert_eq!(report.removed_directories, 1);
    assert_eq!(report.bytes_removed, old.bytes);
    assert_eq!(report.bytes_retained, new.bytes);
    assert!(!older.root().exists());
    assert_eq!(recent.read(&new.id).unwrap(), "recent");
    assert!(unrelated.join("server.runtime.log").exists());
    assert!(base.join("session.jsonl").exists());

    let subsequent = older.save("bash", "after collection").unwrap();
    assert_ne!(subsequent.id, old.id);
    assert!(matches!(
        older.read(&old.id),
        Err(ArtifactError::NotFound(_))
    ));
}

#[test]
fn gc_cleans_aged_temp_files_and_respects_protected_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(temp.path(), "active").unwrap();
    let artifact = store.save("bash", "held").unwrap();
    let stale_base = temp.path().join(".tmp-interrupted");
    let stale_session = store.root().join(".tmp-interrupted");
    let recent_session = store.root().join(".tmp-recent");
    for path in [&stale_base, &stale_session] {
        fs::write(path, b"part").unwrap();
        age(path, Duration::from_secs(60));
    }
    fs::write(&recent_session, b"new").unwrap();

    let policy = ArtifactGcPolicy {
        ttl: Some(Duration::ZERO),
        max_bytes: Some(0),
        temp_ttl: Duration::from_secs(30),
        protected_session_ids: vec!["active".into()],
    };
    let report = ArtifactStore::garbage_collect(temp.path(), &policy).unwrap();
    assert_eq!(report.removed_directories, 0);
    assert_eq!(report.removed_temporary_files, 2);
    assert_eq!(report.bytes_removed, 8);
    assert_eq!(report.bytes_retained, artifact.bytes + 3);
    assert!(artifact.path.exists());
    assert!(recent_session.exists());
    assert!(!stale_base.exists());
    assert!(!stale_session.exists());
}

#[cfg(unix)]
#[test]
fn store_and_gc_reject_artifact_and_session_symlinks() {
    use std::os::unix::fs::symlink;

    let base = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let sensitive = outside.path().join("outside");
    fs::write(&sensitive, "outside content").unwrap();
    let store = ArtifactStore::new(base.path(), "plain").unwrap();
    store.save("bash", "inside").unwrap();
    symlink(&sensitive, store.root().join("999.log")).unwrap();
    symlink(&sensitive, store.root().join("00001000.bash.log")).unwrap();
    symlink(
        outside.path().join("missing"),
        store.root().join("dangling.bash.log"),
    )
    .unwrap();
    symlink(outside.path(), base.path().join("alias")).unwrap();
    let alias = ArtifactStore::new(base.path(), "alias").unwrap();

    for id in ["999", "1000", "dangling"] {
        assert!(matches!(
            store.read(id),
            Err(ArtifactError::PathTraversal(_))
        ));
    }
    assert!(matches!(
        store.save_with_id("00001000", "bash", "data"),
        Err(ArtifactError::PathTraversal(_))
    ));
    assert!(matches!(alias.list(), Err(ArtifactError::PathTraversal(_))));
    assert!(matches!(
        alias.save("bash", "data"),
        Err(ArtifactError::PathTraversal(_))
    ));
    let policy = ArtifactGcPolicy {
        ttl: Some(Duration::ZERO),
        ..ArtifactGcPolicy::default()
    };
    let report = ArtifactStore::garbage_collect(base.path(), &policy).unwrap();
    assert_eq!(report.removed_directories, 0);
    assert_eq!(fs::read_to_string(sensitive).unwrap(), "outside content");
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
}
