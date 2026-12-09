//! Workflow lease contention coverage for a single run identifier.

use super::{tests::TestHost, *};

#[tokio::test(flavor = "current_thread")]
async fn checkpoints_wait_for_manifest_contention() {
    use sha2::{Digest, Sha256};
    use std::{fs, time::Duration};

    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(directory.path());
    let definition = WorkflowDefinition::from_yaml(
        "schema_version: 1\nid: contested\nentry: first\nnodes:\n  - {id: first, type: agent, role: scout}\n",
    )
    .unwrap();
    let run = WorkflowRun::new(
        definition,
        "contested-run",
        Value::Null,
        vec![],
        store,
        Rc::new(TestHost::default()),
    )
    .unwrap();
    let manifest = hex::encode(Sha256::digest(b"contested-run"));
    let runs = directory.path().join("runs");
    fs::create_dir_all(&runs).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(runs.join(format!("{manifest}.lock")))
        .unwrap();
    lock.try_lock().unwrap();
    let (status, ()) = tokio::join!(run.run_until_blocked(), async {
        tokio::time::sleep(Duration::from_millis(40)).await;
        drop(lock);
    });
    assert!(matches!(status.unwrap(), WorkflowStatus::Finished { .. }));
    assert!(run.checkpoint("first").unwrap().is_some());
}
