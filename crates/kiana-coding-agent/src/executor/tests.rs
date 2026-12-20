//! Crash/reconnect state must not re-enable a job or evict another receipt.
use super::{
    journal::{Entry, Files, Journal},
    *,
};

fn pending(n: usize) -> Entry {
    let id = format!("task-{n}");
    Entry {
        terminal: Some(tickets::reject(id.clone(), "test")),
        task_id: id,
        ticket_id: None,
        project: None,
        expires_at: now_ms() + 60_000,
        acknowledged: false,
        sent_at: now_ms(),
    }
}

#[test]
fn the_outbox_only_evicts_finished_deliveries() {
    let mut journal = Journal::default();
    for n in 0..kiana_server::mesh_client::MAX_PENDING_TASKS {
        assert!(journal.room());
        journal.tasks.push(pending(n));
    }
    assert!(!journal.room());
    journal.tasks[0].terminal = None;
    journal.tasks[0].expires_at = 0;
    assert!(!journal.room());
    journal.tasks[1].acknowledged = true;
    assert!(journal.room());
    assert!(journal.find("task-0").is_some());
    assert!(journal.find("task-1").is_none());
    assert_eq!(journal.tasks[0].label(false), "needs_review");
}

#[test]
fn reopening_clears_only_transient_connection_state() {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::new(dir.path()).unwrap();
    let mut journal = Journal {
        online: true,
        tasks: vec![pending(1), pending(2)],
        ..Default::default()
    };
    journal.tasks[0].acknowledged = true;
    files.save(&mut journal).unwrap();
    files.control("pause").unwrap();
    let view: Value = serde_json::from_str(&files.status(true).unwrap()).unwrap();
    assert_eq!(view["online"], false);
    assert_eq!(view["paused"], true);
    let copy = files.load().unwrap();
    assert!(!copy.tasks[0].waiting());
    assert!(copy.tasks[1].waiting());
    assert_eq!(copy.tasks[1].sent_at, 0);
    files.begin().unwrap();
    assert!(files.paused().unwrap());
    files.control("resume").unwrap();
    assert!(!files.paused().unwrap());
}
