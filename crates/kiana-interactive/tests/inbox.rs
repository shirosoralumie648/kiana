use kiana_interactive::workbench::core as workbench;

use std::cell::RefCell;
use std::rc::Rc;

use kiana_session_core::work_protocol::{
    commands::{Acknowledgements, InboxAck, InboxRead, NotificationFact, NotifyAck},
    partitions::{InboxItem, InboxKind},
};
use serde_json::{Value, json};
use workbench::{
    inbox::{InboxPriority, InboxRow, InboxView, NotificationView},
    local_source::LocalForegroundSource,
    store::{Workbench, WorkbenchStore},
};

fn row(id: &str, work: &str, reason: &str, event: &str, priority: InboxPriority) -> InboxRow {
    InboxRow {
        item: InboxItem {
            id: id.into(),
            work_uid: work.into(),
            kind: InboxKind::Attention.into(),
            dedup_key: "shared_wire_key".into(),
            message_key: reason.into(),
            message_args: vec!["subject\x1b]52;c;hidden\x07".into()],
            read: false,
            acknowledged: false,
            detail_id: "detail".into(),
        },
        reason_code: reason.into(),
        source_event_id: event.into(),
        priority,
    }
}

#[test]
fn priority_order_and_three_part_dedup_are_exact() {
    use InboxPriority::*;
    let rows = [
        row("summary", "w", "summary", "e", Summary),
        row("deadline", "w", "deadline", "e", Deadline),
        row("clarification", "w", "clarify", "e", Clarification),
        row("blocking", "w", "block", "e", Blocking),
        row("suggestion", "w", "suggest", "e", Suggestion),
        row("security", "w", "secure", "e", Security),
        row("repeat", "w", "secure", "e", Security),
        row("another-work", "w2", "secure", "e", Security),
        row("another-event", "w", "secure", "e2", Security),
    ];
    let view = InboxView::from_rows(rows);
    assert_eq!(
        view.rows()
            .iter()
            .map(|row| row.item.id.as_str())
            .collect::<Vec<_>>(),
        [
            "security",
            "another-work",
            "another-event",
            "blocking",
            "clarification",
            "deadline",
            "suggestion",
            "summary"
        ]
    );
    assert_eq!(view.unread(), 8);
    assert!(
        view.render()
            .iter()
            .all(|line| !line.contains("hidden") && !line.contains('\x1b'))
    );
}

#[tokio::test]
async fn read_ack_and_seen_are_separate_and_wait_for_server_truth() {
    let frame: Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let initial = serde_json::from_value(frame["payload"].clone()).unwrap();
    let ledger = Rc::new(RefCell::new(Acknowledgements::default()));
    let source = LocalForegroundSource::in_memory(initial).with_commands({
        let ledger = ledger.clone();
        move |request| {
            let mut ledger = ledger.borrow_mut();
            match request.method.as_str() {
                "inbox.read" => ledger.read_inbox(request.decode_params::<InboxRead>().unwrap()),
                "inbox.ack" => ledger.ack_inbox(request.decode_params::<InboxAck>().unwrap()),
                "notify.ack" => {
                    ledger.ack_notification(request.decode_params::<NotifyAck>().unwrap());
                }
                _ => panic!("unexpected write"),
            }
            Ok(json!({"accepted":true}))
        }
    });
    let bench = Workbench::new(Rc::new(source), WorkbenchStore::default().shared());
    bench.reload_snapshot().await.unwrap();
    let before = bench.store.borrow().snapshot().unwrap().clone();
    let original = row("same", "w_01", "attention", "evt", InboxPriority::Blocking);
    let mut view = InboxView::from_rows([original.clone()]);
    let mut notifications = NotificationView::default();
    notifications.project_delivery("same".into());
    let refresh_inbox = || {
        let (read, acknowledged) = ledger.borrow().inbox_status("same");
        let mut row = original.clone();
        row.item.read = read;
        row.item.acknowledged = acknowledged;
        InboxView::from_rows([row])
    };

    bench
        .command(InboxView::ack_request(vec!["same".into()], "ack".into()).unwrap())
        .await
        .unwrap();
    assert!(!view.rows()[0].item.acknowledged);
    view = refresh_inbox();
    assert!(view.rows()[0].item.acknowledged);
    assert_eq!(view.unread(), 1);
    for (fact, key) in [
        (NotificationFact::Dismissed, "dismiss"),
        (NotificationFact::Acted, "acted"),
        (NotificationFact::Seen, "seen"),
    ] {
        bench
            .command(NotificationView::ack_request("same".into(), fact, key.into()).unwrap())
            .await
            .unwrap();
        assert!(ledger.borrow().notification_has("same", fact));
        assert!(!notifications.has_fact("same", fact));
        notifications.project_fact("same".into(), fact);
        assert_eq!(
            notifications.unread(),
            usize::from(fact != NotificationFact::Seen)
        );
        assert_eq!(refresh_inbox().unread(), 1);
    }
    bench
        .command(InboxView::read_request(vec!["same".into()], "read".into()).unwrap())
        .await
        .unwrap();
    assert_eq!(view.unread(), 1);
    assert_eq!(refresh_inbox().unread(), 0);
    assert_eq!(bench.store.borrow().snapshot(), Some(&before));
}

#[tokio::test]
async fn repeated_read_does_not_ack_and_duplicate_event_ids_share_read_state() {
    let mut view = InboxView::from_rows([
        row("original", "w", "same", "e", InboxPriority::Summary),
        row("alias", "w", "same", "e", InboxPriority::Summary),
    ]);
    view.project_read("alias");
    view.project_read("alias");
    assert_eq!(view.unread(), 0);
    assert!(!view.rows()[0].item.acknowledged);
}

#[tokio::test]
async fn refresh_projects_current_server_page_with_optional_priority_metadata() {
    use kiana_session_core::work_protocol::partitions::{InboxReadParams, ReadParams};
    let input: Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let initial = serde_json::from_value(input["payload"].clone()).unwrap();
    let row = row("i", "w_01", "security", "event", InboxPriority::Security);
    let mut item = serde_json::to_value(row.item).unwrap();
    item["priority"] = json!("security");
    item["reason_code"] = json!("security");
    item["source_event_id"] = json!("event");
    item["acknowledged"] = json!(true);
    let seq = Rc::new(std::cell::Cell::new(1));
    let source = LocalForegroundSource::in_memory(initial).with_reads({
        let seq = seq.clone();
        move |request| {
            assert_eq!(request.method, "inbox.list");
            Ok(json!({
                "items":[item],"counts":{"receipt":0,"failure":0,"needs_user":1,"approval":0,"unread":1},
                "as_of_seq":seq.get(),"etag":"inbox-etag"
            }))
        }
    });
    let bench = Workbench::new(Rc::new(source), WorkbenchStore::default().shared());
    bench.reload_snapshot().await.unwrap();
    let params = InboxReadParams {
        kind: None,
        read: None,
        page: ReadParams::default(),
    };
    assert!(!bench.refresh_inbox(&params).await.unwrap());
    seq.set(0);
    assert!(bench.refresh_inbox(&params).await.unwrap());
    let store = bench.store.borrow();
    let rows = store.inbox().rows();
    assert_eq!(rows[0].priority, InboxPriority::Security);
    assert!(rows[0].item.acknowledged);
    assert_eq!(store.inbox().unread(), 1);
}
