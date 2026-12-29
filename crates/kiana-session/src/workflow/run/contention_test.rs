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

use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::workflow::{AgentInvocation, AgentRecovery, CommandInvocation, CommandOutput};
use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointError;

const RUN_ID: &str = "counted-run";

#[test]
fn legacy_handles_cannot_release_a_durable_pause() {
    let dir = tempfile::tempdir().unwrap();
    let host = Rc::new(CountingHost::default());
    let run = counted_run(dir.path(), host.clone());
    run.pause_downstream();
    let pause = run.pause_id().unwrap().unwrap();
    run.resume_downstream();
    assert_eq!(run.status(), WorkflowStatus::Paused);
    assert_eq!(run.pause_id().unwrap().as_deref(), Some(pause.as_str()));
    assert_eq!(host.calls.get(), 0);
}

#[test]
fn legacy_pause_cancels_if_its_storage_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let run = counted_run(dir.path(), Rc::new(CountingHost::default()));
    std::fs::write(dir.path().join("runs"), b"not a directory").unwrap();
    run.pause_downstream();
    assert!(run.cancellation_token().is_cancelled());
    std::fs::remove_file(dir.path().join("runs")).unwrap();
    assert!(matches!(run.status(), WorkflowStatus::Failed { .. }));
}

#[test]
fn pause_and_resume_from_another_handle_update_live_status() {
    let dir = tempfile::tempdir().unwrap();
    let host = Rc::new(CountingHost::default());
    let first = counted_run(dir.path(), host.clone());
    let second = counted_run(dir.path(), host);
    assert_eq!(first.status(), WorkflowStatus::Ready);
    let pause = second.try_pause_downstream().unwrap();
    let snapshot = first.snapshot().unwrap();
    assert_eq!(snapshot.status, WorkflowStatus::Paused);
    assert_eq!(snapshot.pause_id.as_deref(), Some(pause.as_str()));
    assert_eq!(first.status(), WorkflowStatus::Paused);
    second.resume_downstream_at(Some(&pause)).unwrap();
    let snapshot = first.snapshot().unwrap();
    assert_eq!(snapshot.status, WorkflowStatus::Ready);
    assert_eq!(snapshot.pause_id, None);
    assert_eq!(first.status(), WorkflowStatus::Ready);
}

#[test]
fn failed_pause_write_does_not_report_a_pause() {
    let dir = tempfile::tempdir().unwrap();
    let run = counted_run(dir.path(), Rc::new(CountingHost::default()));
    std::fs::write(dir.path().join("runs"), b"not a directory").unwrap();
    assert!(run.try_pause_downstream().is_err());
    assert!(matches!(run.status(), WorkflowStatus::Failed { .. }));
    std::fs::remove_file(dir.path().join("runs")).unwrap();
    assert_eq!(run.status(), WorkflowStatus::Ready);
}

#[tokio::test(flavor = "current_thread")]
async fn pause_during_first_step_survives_restart_and_confirmation_is_bound() {
    let dir = tempfile::tempdir().unwrap();
    let host = Rc::new(CountingHost {
        hold_execution: true,
        ..Default::default()
    });
    let definition = WorkflowDefinition::from_yaml(
        "schema_version: 1\nid: pause-test\nentry: first\nnodes:\n  - {id: first, type: agent, role: scout, next: second}\n  - {id: second, type: agent, role: scout}\n",
    ).unwrap();
    let open = || {
        WorkflowRun::new(
            definition.clone(),
            RUN_ID,
            Value::Null,
            vec![],
            WorkflowCheckpointStore::new(dir.path()),
            host.clone(),
        )
        .unwrap()
    };
    let run = open();
    let mut driver = Box::pin(run.run_until_blocked());
    tokio::select! {
        () = host.entered.notified() => {}
        result = driver.as_mut() => panic!("first step finished early: {result:?}"),
    }
    let old_pause = run.try_pause_downstream().unwrap();
    host.release.notify_one();
    assert_eq!(driver.await.unwrap(), WorkflowStatus::Paused);
    assert_eq!(host.calls.get(), 1);
    drop(run);
    let restored = open();
    assert_eq!(restored.status(), WorkflowStatus::Paused);
    assert_eq!(
        restored.pause_id().unwrap().as_deref(),
        Some(old_pause.as_str())
    );
    assert!(restored.checkpoint("first").unwrap().is_some());
    assert!(restored.checkpoint("second").unwrap().is_none());
    let new_pause = restored.try_pause_downstream().unwrap();
    assert!(restored.resume_downstream_at(Some(&old_pause)).is_err());
    assert_eq!(restored.status(), WorkflowStatus::Paused);
    restored.resume_downstream_at(Some(&new_pause)).unwrap();
    restored.resume_downstream_at(Some(&new_pause)).unwrap();
    let mut driver = Box::pin(restored.run_until_blocked());
    tokio::select! {
        () = host.entered.notified() => {}
        result = driver.as_mut() => panic!("second step finished early: {result:?}"),
    }
    assert_eq!(host.calls.get(), 2);
    host.release.notify_one();
    assert!(matches!(
        driver.await.unwrap(),
        WorkflowStatus::Finished { .. }
    ));
    assert_eq!(host.calls.get(), 2);
}

fn manifest_lock_path(root: &Path) -> PathBuf {
    let hash = hex::encode(Sha256::digest(RUN_ID.as_bytes()));
    root.join("runs").join(format!("{hash}.lock"))
}

#[derive(Default)]
struct CountingHost {
    calls: Cell<usize>,
    auth_checks: Cell<usize>,
    deny_second_auth: Cell<bool>,
    hold_manifest: Option<PathBuf>,
    held_lock: RefCell<Option<File>>,
    hold_execution: bool,
    entered: Notify,
    release: Notify,
    lose_confirmation: Cell<bool>,
    writes_external: bool,
    external_writes: Cell<usize>,
    recovery: RefCell<Option<AgentRecovery>>,
    operation_ids: RefCell<Vec<String>>,
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for CountingHost {
    fn authorization(&self) -> Option<futures::future::LocalBoxFuture<'_, Result<(), String>>> {
        if !self.deny_second_auth.get() {
            return None;
        }
        Some(Box::pin(async {
            self.auth_checks.set(self.auth_checks.get() + 1);
            if self.auth_checks.get() == 2 {
                return Err("authorization changed before dispatch".into());
            }
            Ok(())
        }))
    }

    async fn agent(&self, _: AgentInvocation) -> Result<Value, String> {
        self.count_call().await?;
        Ok(json!({"value": 42}))
    }

    async fn recover_agent(
        &self,
        _: &str,
        _: &str,
        operation_id: &str,
    ) -> Result<AgentRecovery, String> {
        assert_eq!(
            self.operation_ids.borrow().last().map(String::as_str),
            Some(operation_id)
        );
        Ok(self
            .recovery
            .borrow_mut()
            .take()
            .unwrap_or(AgentRecovery::Unknown))
    }

    async fn command(&self, invocation: CommandInvocation) -> Result<CommandOutput, String> {
        self.count_call().await?;
        Ok(CommandOutput {
            snapshot: invocation.snapshot,
            stdout: "original output".into(),
            stderr: String::new(),
            exit_code: Some(0),
            receipt: json!({"id": "original-receipt", "cost": 1}),
        })
    }
}

impl CountingHost {
    async fn count_call(&self) -> Result<(), String> {
        self.calls.set(self.calls.get() + 1);
        self.operation_ids
            .borrow_mut()
            .push(crate::workflow::current_workflow_operation_id().unwrap());
        if self.hold_execution {
            self.entered.notify_one();
            self.release.notified().await;
        }
        if let Some(path) = &self.hold_manifest {
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .unwrap();
            lock.try_lock().unwrap();
            *self.held_lock.borrow_mut() = Some(lock);
            self.entered.notify_one();
        }
        if self.writes_external {
            self.external_writes.set(self.external_writes.get() + 1);
        }
        if self.lose_confirmation.get() {
            return Err("acknowledgement lost".into());
        }
        Ok(())
    }
}

fn counted_run(root: &Path, host: Rc<CountingHost>) -> WorkflowRun {
    let definition = WorkflowDefinition::from_yaml(
        "schema_version: 1\nid: counted\nentry: first\nnodes:\n  - {id: first, type: agent, role: scout, retries: 2}\n",
    )
    .unwrap();
    WorkflowRun::new(
        definition,
        RUN_ID,
        Value::Null,
        vec![],
        WorkflowCheckpointStore::new(root),
        host,
    )
    .unwrap()
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn publication_timeout_recovers_the_original_result_live_and_after_restart() {
    for restart in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let host = Rc::new(CountingHost {
            hold_manifest: Some(manifest_lock_path(dir.path())),
            ..Default::default()
        });
        let run = counted_run(dir.path(), host.clone());
        let error = run.run_until_blocked().await.unwrap_err();
        assert!(matches!(&error, WorkflowError::Checkpoint(error) if error.is_lock_busy()));
        assert!(run.checkpoint("first").unwrap().is_none());
        assert_eq!(host.calls.get(), 1);

        drop(host.held_lock.borrow_mut().take());
        let resumed = if restart {
            drop(run);
            counted_run(dir.path(), host.clone())
        } else {
            run
        };
        assert!(matches!(
            resumed.status(),
            WorkflowStatus::Failed { node_id, message }
                if node_id == "first" && message == error.to_string()
        ));
        assert!(resumed.replay_node("first").is_err());
        assert!(matches!(
            resumed.run_until_blocked().await.unwrap(),
            WorkflowStatus::Finished { output, .. } if output == json!({"value": 42})
        ));
        let reopened = counted_run(dir.path(), host.clone());
        assert!(matches!(reopened.status(), WorkflowStatus::Finished { .. }));
        assert_eq!(host.calls.get(), 1);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_second_handle_cannot_invalidate_while_the_first_host_is_executing() {
    let dir = tempfile::tempdir().unwrap();
    let host = Rc::new(CountingHost {
        hold_execution: true,
        ..Default::default()
    });
    let a = counted_run(dir.path(), host.clone());
    let (result, b) = tokio::join!(a.run_until_blocked(), async {
        host.entered.notified().await;
        let b = counted_run(dir.path(), host.clone());
        for error in [
            b.replay_node("first").unwrap_err(),
            b.replay_node_async("first").await.unwrap_err(),
            b.run_until_blocked().await.unwrap_err(),
        ] {
            assert!(matches!(
                error,
                WorkflowError::Checkpoint(WorkflowCheckpointError::ExecutionActive(_))
            ));
        }
        let store = WorkflowCheckpointStore::new(dir.path());
        assert!(matches!(
            store.invalidate(RUN_ID, &["first".into()]),
            Err(WorkflowCheckpointError::ExecutionActive(_))
        ));
        host.release.notify_one();
        b
    });
    assert!(matches!(result.unwrap(), WorkflowStatus::Finished { .. }));
    assert!(matches!(
        b.run_until_blocked().await.unwrap(),
        WorkflowStatus::Finished { .. }
    ));
    assert_eq!(host.calls.get(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn authorization_lost_after_reservation_reopens_as_never_dispatched() {
    let dir = tempfile::tempdir().unwrap();
    let host = Rc::new(CountingHost {
        deny_second_auth: Cell::new(true),
        ..Default::default()
    });
    let run = counted_run(dir.path(), host.clone());
    assert!(matches!(
        run.run_until_blocked().await,
        Err(WorkflowError::Boundary(_))
    ));
    assert_eq!(host.calls.get(), 0);
    drop(run);

    host.deny_second_auth.set(false);
    let restored = counted_run(dir.path(), host.clone());
    assert_eq!(restored.status(), WorkflowStatus::Ready);
    assert!(matches!(
        restored.run_until_blocked().await.unwrap(),
        WorkflowStatus::Finished { .. }
    ));
    assert_eq!(host.calls.get(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn lost_confirmation_waits_for_evidence_or_explicit_replay() {
    for recovery in [
        None,
        Some(AgentRecovery::Completed(json!({"original": true}))),
        Some(AgentRecovery::ReadOnly),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let read_only = matches!(recovery, Some(AgentRecovery::ReadOnly));
        let host = Rc::new(CountingHost {
            lose_confirmation: Cell::new(true),
            writes_external: !read_only,
            ..Default::default()
        });
        let run = counted_run(dir.path(), host.clone());
        assert!(matches!(
            run.run_until_blocked().await.unwrap(),
            WorkflowStatus::Failed { message, .. } if message.contains("acknowledgement lost")
                && message.contains("reconcile")
        ));
        // The YAML requests two retries. The host received a single call whose
        // result is ambiguous, so neither the runner nor the host retries it.
        assert_eq!(host.calls.get(), 1);
        let original_id = host.operation_ids.borrow()[0].clone();
        drop(run);
        host.lose_confirmation.set(false);
        let run = counted_run(dir.path(), host.clone());

        let explicit = recovery.is_none();
        *host.recovery.borrow_mut() = recovery;
        let resumed = run.run_until_blocked().await.unwrap();
        if explicit {
            assert!(matches!(
                resumed,
                WorkflowStatus::Failed { message, .. } if message.contains(&original_id)
            ));
            assert_eq!(host.external_writes.get(), 1);
            let stale = counted_run(dir.path(), host.clone());
            run.replay_node("first").unwrap();
            assert!(matches!(
                stale.run_until_blocked().await,
                Err(WorkflowError::Checkpoint(
                    WorkflowCheckpointError::ReplayChanged(_)
                ))
            ));
            assert!(matches!(
                run.run_until_blocked().await.unwrap(),
                WorkflowStatus::Finished { .. }
            ));
            assert_eq!(host.calls.get(), 2);
            assert_eq!(host.external_writes.get(), 2);
            assert_ne!(host.operation_ids.borrow()[1], original_id);
        } else if read_only {
            assert!(matches!(resumed, WorkflowStatus::Finished { .. }));
            assert_eq!(host.calls.get(), 2);
            assert_eq!(host.external_writes.get(), 0);
            assert_eq!(host.operation_ids.borrow()[1], original_id);
        } else {
            assert!(matches!(
                resumed,
                WorkflowStatus::Finished { output, .. } if output == json!({"original": true})
            ));
            assert_eq!(host.calls.get(), 1);
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_the_executor_leaves_a_dispatched_attempt_to_reconcile() {
    let dir = tempfile::tempdir().unwrap();
    let host = Rc::new(CountingHost {
        hold_execution: true,
        ..Default::default()
    });
    let a = counted_run(dir.path(), host.clone());
    let mut drive = Box::pin(a.run_until_blocked());
    tokio::select! {
        () = host.entered.notified() => {}
        result = drive.as_mut() => panic!("host completed early: {result:?}"),
    }
    drop(drive);
    drop(a);

    let b = counted_run(dir.path(), host.clone());
    let operation_id = host.operation_ids.borrow()[0].clone();
    assert!(matches!(
        b.run_until_blocked().await.unwrap(),
        WorkflowStatus::Failed { message, .. } if message.contains(&operation_id)
    ));
    assert_eq!(host.calls.get(), 1);
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn completed_command_preserves_the_original_receipt_after_contention() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(dir.path());
    let host = Rc::new(CountingHost {
        hold_manifest: Some(manifest_lock_path(dir.path())),
        ..Default::default()
    });
    let definition = WorkflowDefinition::from_yaml(
        "schema_version: 1\nid: counted\nentry: first\nnodes:\n  - {id: first, type: command, argv: [echo, ok]}\n",
    )
    .unwrap();
    let open = || {
        WorkflowRun::new(
            definition.clone(),
            RUN_ID,
            Value::Null,
            vec![],
            store.clone(),
            host.clone(),
        )
        .unwrap()
    };
    let run = open();
    let (status, ()) = tokio::join!(run.run_until_blocked(), async {
        host.entered.notified().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(host.held_lock.borrow_mut().take());
    });
    assert!(matches!(status.unwrap(), WorkflowStatus::Finished { .. }));
    drop(run);

    let reopened = open();
    let WorkflowStatus::Finished { output, .. } = reopened.run_until_blocked().await.unwrap()
    else {
        panic!("the saved command result was not restored");
    };
    assert_eq!(
        output["receipt"],
        json!({"id": "original-receipt", "cost": 1})
    );
    assert_eq!(output["stdout"], "original output");
    assert_eq!(host.calls.get(), 1);
}
