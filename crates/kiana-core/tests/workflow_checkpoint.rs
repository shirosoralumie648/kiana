#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::sync::{Arc, Barrier};

use kiana_core::storage::workflow_checkpoint::{WorkflowCheckpointError, WorkflowCheckpointStore};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn checkpoint_reopens_with_canonical_deduplication_and_exact_integers() {
    let directory = tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(directory.path());
    let left = json!({"z": ["seed", {"y": false, "x": 1}], "a": u64::MAX});
    let right = json!({"a": u64::MAX, "z": ["seed", {"x": 1, "y": false}]});

    let first = store.save("run/a", "../dependency", 2, &left).unwrap();
    let second = store.save("run/b", "same-content", 7, &right).unwrap();
    assert_eq!(first.artifact_sha256, second.artifact_sha256);
    assert_eq!(
        fs::read_dir(directory.path().join("artifacts"))
            .unwrap()
            .count(),
        1
    );
    drop(store);

    let reopened = WorkflowCheckpointStore::new(directory.path());
    let restored = reopened.load("run/a", "../dependency").unwrap().unwrap();
    assert_eq!(restored, first);
    assert_eq!(restored.artifact["a"].as_u64(), Some(u64::MAX));
    assert_eq!(
        reopened.load("run/b", "same-content").unwrap(),
        Some(second)
    );
    assert!(reopened.load_run("missing").unwrap().is_empty());
}

#[test]
fn replay_invalidation_is_run_local_and_preserves_upstream_references() {
    let directory = tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(directory.path());
    let upstream = store.save("run", "source", 1, &json!({"seed": 8})).unwrap();
    let review = store
        .save("run", "review", 2, &json!({"attempt": 1}))
        .unwrap();
    store
        .save("run", "deliver", 2, &json!({"receipt": "r1"}))
        .unwrap();
    store.save("other", "review", 2, &review.artifact).unwrap();

    assert!(matches!(
        store.invalidate("run", &["review".into(), "".into()]),
        Err(WorkflowCheckpointError::EmptyId("node ID")),
    ));
    assert_eq!(store.load_run("run").unwrap().len(), 3);
    store
        .invalidate("run", &["review".into(), "deliver".into()])
        .unwrap();

    let reopened = WorkflowCheckpointStore::new(directory.path());
    let remaining = reopened.load_run("run").unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining["source"], upstream);
    assert_eq!(reopened.load("other", "review").unwrap(), Some(review));
    let replayed = reopened
        .save("run", "review", 2, &json!({"attempt": 2}))
        .unwrap();
    assert_eq!(store.load("run", "review").unwrap(), Some(replayed));
    assert!(store.load("run", "deliver").unwrap().is_none());
}

#[test]
fn stale_writes_and_corruption_are_visible_to_the_caller() {
    let directory = tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(directory.path());
    let checkpoint = store.save("run", "test", 3, &json!("passed")).unwrap();
    assert!(matches!(
        store.save("run", "test", 2, &json!("old output")),
        Err(WorkflowCheckpointError::StaleRevision {
            stored: 3,
            attempted: 2,
            ..
        }),
    ));
    assert_eq!(store.load("run", "test").unwrap(), Some(checkpoint.clone()));

    let artifact = directory
        .path()
        .join("artifacts")
        .join(format!("{}.json", checkpoint.artifact_sha256));
    fs::write(&artifact, "\"altered\"").unwrap();
    assert!(matches!(
        store.load("run", "test"),
        Err(WorkflowCheckpointError::InvalidArtifact(key)) if key == checkpoint.artifact_sha256,
    ));
    assert!(matches!(
        store.save("run", "test", 4, &json!("passed")),
        Err(WorkflowCheckpointError::InvalidArtifact(_)),
    ));
    fs::remove_file(&artifact).unwrap();
    assert!(matches!(
        store.load_run("run"),
        Err(WorkflowCheckpointError::InvalidArtifact(_))
    ));
}

#[test]
fn concurrent_node_writes_do_not_lose_manifest_entries() {
    let directory = tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(directory.path());
    let barrier = Arc::new(Barrier::new(4));
    std::thread::scope(|scope| {
        for index in 0..4 {
            let store = store.clone();
            let barrier = barrier.clone();
            scope.spawn(move || {
                barrier.wait();
                store
                    .save("one-run", &format!("node-{index}"), 1, &json!(index))
                    .unwrap();
            });
        }
    });
    let checkpoints = store.load_run("one-run").unwrap();
    assert_eq!(checkpoints.len(), 4);
    for index in 0..4 {
        assert_eq!(checkpoints[&format!("node-{index}")].artifact, json!(index));
    }
}
