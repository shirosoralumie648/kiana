use super::*;
use crate::session_writer_lease::{SessionWriterLease, bound::BoundRequest};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use std::time::Duration;

fn writer(dir: &tempfile::TempDir) -> (SessionManager, String) {
    let root = dir.path().to_string_lossy().into_owned();
    let mut manager = SessionManager::create(&root, Some(&root), None).unwrap();
    manager.append_model_change("local", "one").unwrap();
    manager
        .append_message(AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("first".into()),
            timestamp: 1,
        })))
        .unwrap();
    let path = manager.get_session_file().unwrap().to_string();
    (manager, path)
}

#[test]
fn changed_model_is_rejected_before_writer_release() {
    let dir = tempfile::tempdir().unwrap();
    let (mut manager, path) = writer(&dir);
    let mut request = BoundRequest::publish(Path::new(&path), &manager.bound_selection()).unwrap();
    manager.append_model_change("local", "two").unwrap();
    assert_eq!(manager.poll_bound_takeover_request().unwrap(), Some(false));
    assert!(!manager.is_read_only());
    assert!(request.rejected().unwrap());
    assert!(SessionWriterLease::acquire_fresh_for_session(Path::new(&path), None, false).is_err());
    request.finish(Duration::from_secs(1)).unwrap();
}

#[test]
fn shared_writer_lease_is_not_released() {
    let dir = tempfile::tempdir().unwrap();
    let (mut manager, path) = writer(&dir);
    let shared = SessionWriterLease::acquire(Path::new(&path)).unwrap();
    let mut request = BoundRequest::publish(Path::new(&path), &manager.bound_selection()).unwrap();
    assert_eq!(manager.poll_bound_takeover_request().unwrap(), Some(false));
    assert!(!manager.is_read_only());
    assert!(request.rejected().unwrap());
    drop(shared);
    request.finish(Duration::from_secs(1)).unwrap();
}

#[test]
fn matching_request_releases_unique_writer() {
    let dir = tempfile::tempdir().unwrap();
    let (mut manager, path) = writer(&dir);
    let mut request = BoundRequest::publish(Path::new(&path), &manager.bound_selection()).unwrap();
    assert_eq!(manager.poll_bound_takeover_request().unwrap(), Some(true));
    assert!(manager.is_read_only());
    let new_writer =
        SessionWriterLease::acquire_fresh_for_session(Path::new(&path), None, false).unwrap();
    request.finish(Duration::from_secs(1)).unwrap();
    drop(new_writer);
}
fn wait_for_request(path: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some((gate, _, _)) = pending_under_gate(Path::new(path)).unwrap() {
            drop(gate);
            return;
        }
        assert!(Instant::now() < deadline, "bound request was not published");
        std::thread::yield_now();
    }
}

#[test]
fn model_change_during_wait_does_not_release_original_writer() {
    let dir = tempfile::tempdir().unwrap();
    let (mut manager, path) = writer(&dir);
    let mut reader = SessionManager::open_read_only(&path, None, None).unwrap();
    let task = std::thread::spawn(move || reader.upgrade_to_writer_bound(Duration::from_secs(5)));
    wait_for_request(&path);
    manager.append_model_change("local", "two").unwrap();
    assert_eq!(manager.poll_bound_takeover_request().unwrap(), Some(false));
    let error = task
        .join()
        .unwrap()
        .expect_err("changed model must reject takeover");
    assert!(error.to_string().contains("writer rejected"), "{error}");
    assert!(!manager.is_read_only());
    assert!(SessionWriterLease::acquire_fresh_for_session(Path::new(&path), None, false).is_err());
}

#[test]
fn bound_reader_and_writer_handoff_matching_selection() {
    let dir = tempfile::tempdir().unwrap();
    let (mut manager, path) = writer(&dir);
    let mut reader = SessionManager::open_read_only(&path, None, None).unwrap();
    let task = std::thread::spawn(move || {
        reader.upgrade_to_writer_bound(Duration::from_secs(5))?;
        Ok::<_, SessionManagerError>(reader)
    });
    wait_for_request(&path);
    assert_eq!(manager.poll_bound_takeover_request().unwrap(), Some(true));
    let reader = task.join().unwrap().unwrap();
    assert!(manager.is_read_only());
    assert!(!reader.is_read_only());
    assert_eq!(
        reader.build_session_context().model.unwrap().model_id,
        "one"
    );
}

#[test]
fn legacy_writer_ignores_bound_request_and_keeps_lease() {
    let dir = tempfile::tempdir().unwrap();
    let (manager, path) = writer(&dir);
    let mut request = BoundRequest::publish(Path::new(&path), &manager.bound_selection()).unwrap();
    assert!(
        !manager.takeover_requested(),
        "legacy writer must not see bound marker"
    );
    assert!(!manager.is_read_only());
    request.finish(Duration::from_secs(1)).unwrap();
}
#[test]
fn cancellation_after_acquiring_lease_does_not_commit_reader() {
    let dir = tempfile::tempdir().unwrap();
    let (mut writer, path) = writer(&dir);
    let reader = SessionManager::open_read_only(&path, None, None).unwrap();
    writer.release_writer_lease();
    let plan = reader.plan_bound_takeover().unwrap();
    let cancel = CancellationToken::new();
    let worker_cancel = cancel.clone();
    let (acquired_tx, acquired_rx) = std::sync::mpsc::sync_channel(0);
    let (resume_tx, resume_rx) = std::sync::mpsc::sync_channel(0);
    let task = std::thread::spawn(move || {
        plan.wait_inner(Duration::from_secs(5), Some(&worker_cancel), || {
            acquired_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
        })
    });
    acquired_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("lease acquired");
    cancel.cancel();
    resume_tx.send(()).unwrap();
    let error = match task.join().unwrap() {
        Ok(_) => panic!("cancelled request must not return a lease"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("cancelled after lease acquisition"),
        "{error}"
    );
    assert!(reader.is_read_only());
    assert!(SessionWriterLease::acquire_fresh_for_session(Path::new(&path), None, false).is_ok());
}

#[test]
fn dropping_prepared_lease_does_not_commit_reader() {
    let dir = tempfile::tempdir().unwrap();
    let (mut writer, path) = writer(&dir);
    let reader = SessionManager::open_read_only(&path, None, None).unwrap();
    writer.release_writer_lease();
    let prepared = reader
        .plan_bound_takeover()
        .unwrap()
        .wait(Duration::ZERO, None)
        .unwrap();
    assert!(matches!(
        SessionWriterLease::acquire(Path::new(&path)),
        Err(SessionWriterLeaseError::Busy { .. })
    ));
    drop(prepared);
    assert!(reader.is_read_only());
    assert!(SessionWriterLease::acquire_fresh_for_session(Path::new(&path), None, false).is_ok());
}

#[test]
fn changed_reader_identity_after_prepare_releases_unshared_lease() {
    let dir = tempfile::tempdir().unwrap();
    let (mut writer, path) = writer(&dir);
    let mut reader = SessionManager::open_read_only(&path, None, None).unwrap();
    writer.release_writer_lease();
    let prepared = reader
        .plan_bound_takeover()
        .unwrap()
        .wait(Duration::ZERO, None)
        .unwrap();
    assert!(SessionWriterLease::acquire(Path::new(&path)).is_err());
    reader.session_id.push_str("-changed");
    assert!(reader.commit_bound_takeover(prepared).is_err());
    assert!(reader.is_read_only());
    assert!(SessionWriterLease::try_acquire_fresh(Path::new(&path)).is_ok());
}

#[test]
fn external_file_change_is_rejected_without_releasing_writer() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let (mut manager, path) = writer(&dir);
    let mut request = BoundRequest::publish(Path::new(&path), &manager.bound_selection()).unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"\n")
        .unwrap();
    assert!(manager.poll_bound_takeover_request().is_err());
    assert!(!manager.is_read_only());
    assert!(request.rejected().unwrap());
    assert!(SessionWriterLease::acquire_fresh_for_session(Path::new(&path), None, false).is_err());
    request.finish(Duration::from_secs(1)).unwrap();
}
