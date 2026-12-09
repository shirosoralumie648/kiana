use kiana_interactive::workbench::operations;

use std::{
    collections::BTreeMap,
    io,
    process::Command,
    sync::{Arc, Mutex},
};

use kiana_config::settings::EffectiveNotificationsSettings;
use kiana_session_core::work_protocol::commands::{Acknowledgements, NotificationFact, NotifyAck};
use operations::{
    capability::{TerminalCapabilityMatrix, TerminalProbe, TerminalSize},
    i18n::Locale,
    notify::{
        AttentionKind, DeliveryContext, DeliveryLevel, DeliveryPolicy, NotificationJournal,
        NotificationOutbox, OutboxEntry, OutboxItem,
    },
};

#[derive(Clone, Default)]
struct Journal {
    rows: Arc<Mutex<BTreeMap<String, OutboxEntry>>>,
    fail_next: Arc<Mutex<bool>>,
}

impl NotificationJournal for Journal {
    fn load(&mut self) -> io::Result<Vec<OutboxEntry>> {
        Ok(self.rows.lock().unwrap().values().cloned().collect())
    }

    fn store(&mut self, entries: &[OutboxEntry]) -> io::Result<()> {
        if std::mem::take(&mut *self.fail_next.lock().unwrap()) {
            return Err(io::Error::other("injected write failure"));
        }
        let mut rows = self.rows.lock().unwrap();
        for entry in entries {
            rows.insert(entry.item.id.clone(), entry.clone());
        }
        Ok(())
    }
}

fn terminal() -> TerminalCapabilityMatrix {
    TerminalCapabilityMatrix::detect(
        TerminalProbe {
            term: "xterm",
            tty: true,
            osc9: true,
            ..Default::default()
        },
        TerminalSize::new(80, 24),
    )
}

fn context(terminal: &TerminalCapabilityMatrix) -> DeliveryContext<'_> {
    DeliveryContext {
        now_ms: 0,
        connected: true,
        dialog_open: false,
        settings: EffectiveNotificationsSettings {
            enabled: true,
            osc9: false,
        },
        terminal,
        locale: Locale::En,
    }
}

fn item(id: &str, work: &str) -> OutboxItem {
    OutboxItem {
        id: id.into(),
        work_uid: work.into(),
        kind: AttentionKind::Proactive,
        dedup_key: id.into(),
        level: DeliveryLevel::Active,
        blocking: false,
        safety: false,
        queued_at_ms: 0,
    }
}

#[test]
fn persisted_before_delivery() {
    let journal = Journal::default();
    let mut outbox = NotificationOutbox::open(journal.clone()).unwrap();
    *journal.fail_next.lock().unwrap() = true;
    assert!(outbox.enqueue(item("n1", "w1")).is_err());
    let terminal = terminal();
    let context = context(&terminal);
    assert!(
        !outbox
            .deliver_next(&context, |_| panic!("delivered unpersisted item"))
            .unwrap()
    );
    outbox.enqueue(item("n1", "w1")).unwrap();
    assert!(
        outbox
            .deliver_next(&context, |delivery| {
                assert_eq!(delivery.ids, ["n1"]);
                assert!(journal.rows.lock().unwrap().contains_key("n1"));
                Ok(())
            })
            .unwrap()
    );
    assert!(journal.rows.lock().unwrap()["n1"].delivery.is_some());
}

#[test]
fn no_loss_on_disconnect() {
    let journal = Journal::default();
    let terminal = terminal();
    let mut context = context(&terminal);
    context.connected = false;
    let mut outbox = NotificationOutbox::open(journal.clone()).unwrap();
    assert!(outbox.enqueue(item("one", "w1")).unwrap());
    let mut duplicate = item("other-id", "w1");
    duplicate.dedup_key = "one".into();
    assert!(!outbox.enqueue(duplicate).unwrap());
    assert!(
        !outbox
            .deliver_next(&context, |_| panic!("delivered while disconnected"))
            .unwrap()
    );
    drop(outbox);
    let mut outbox = NotificationOutbox::open(journal.clone()).unwrap();
    context.connected = true;
    context.dialog_open = true;
    assert!(
        !outbox
            .deliver_next(&context, |_| panic!("interrupted an approval"))
            .unwrap()
    );
    context.dialog_open = false;
    assert!(
        outbox
            .deliver_next(&context, |_| Err(io::Error::from(
                io::ErrorKind::BrokenPipe
            )))
            .is_err()
    );
    assert!(outbox.deliver_next(&context, |_| Ok(())).unwrap());
    let mut restarted = NotificationOutbox::open(journal).unwrap();
    assert!(
        !restarted
            .deliver_next(&context, |_| panic!("delivered twice"))
            .unwrap()
    );
}

#[test]
fn osc9_opt_in() {
    // The probe gates delivery, while the formatter selects a protocol from
    // the process terminal profile. Use an isolated xterm profile so the
    // surrounding terminal and other tests cannot change the expected frame.
    const CHILD_PROFILE: &str = "KIANA_TEST_NOTIFICATION_OUTBOX_XTERM";
    if std::env::var_os(CHILD_PROFILE).is_none() {
        let mut command = Command::new(std::env::current_exe().expect("test binary"));
        command
            .args(["--exact", "osc9_opt_in", "--nocapture"])
            .env(CHILD_PROFILE, "1")
            .env("TERM", "xterm");
        for key in [
            "TERM_PROGRAM",
            "KIANA_NOTIFICATIONS",
            "TMUX",
            "STY",
            "KITTY_WINDOW_ID",
            "VTE_VERSION",
            "GHOSTTY_RESOURCES_DIR",
        ] {
            command.env_remove(key);
        }
        let output = command.output().expect("run isolated notification test");
        assert!(
            output.status.success(),
            "isolated notification test failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }

    let terminal = terminal();
    for enabled in [false, true] {
        for osc9 in [false, true] {
            let mut outbox = NotificationOutbox::open(Journal::default()).unwrap();
            let mut notification = item("n1", "w1\x1b]0;injected\x07\u{202e}approve");
            notification.kind = AttentionKind::PlanApproval;
            outbox.enqueue(notification).unwrap();
            let context = DeliveryContext {
                settings: EffectiveNotificationsSettings { enabled, osc9 },
                ..context(&terminal)
            };
            assert!(
                outbox
                    .deliver_next(&context, |delivery| {
                        assert_eq!(delivery.osc9.is_some(), enabled && osc9);
                        if let Some(osc) = &delivery.osc9 {
                            assert_eq!(osc, "\x1b]9;Kiana: Work has a plan for review\x1b\\");
                        }
                        Ok(())
                    })
                    .unwrap()
            );
        }
    }
}

#[test]
fn throttle_shared() {
    let terminal = terminal();
    let journal = Journal::default();
    let mut outbox = NotificationOutbox::open(journal.clone()).unwrap();
    for index in 0..6 {
        let mut notification = item(&format!("n{index}"), &format!("w{index}"));
        if index % 2 == 0 {
            notification.level = DeliveryLevel::Immediate;
        }
        outbox.enqueue(notification).unwrap();
        let context = DeliveryContext {
            settings: EffectiveNotificationsSettings {
                enabled: true,
                osc9: index % 2 == 0,
            },
            ..context(&terminal)
        };
        assert!(
            outbox
                .deliver_next(&context, |delivery| {
                    assert!(delivery.level >= DeliveryLevel::Active);
                    Ok(())
                })
                .unwrap()
        );
    }
    let mut restored = NotificationOutbox::open(journal).unwrap();
    restored.enqueue(item("later", "another")).unwrap();
    restored
        .deliver_next(&context(&terminal), |delivery| {
            assert_eq!(
                (delivery.level, delivery.policy),
                (DeliveryLevel::Inbox, DeliveryPolicy::Throttled)
            );
            Ok(())
        })
        .unwrap();
    let exempt = OutboxItem {
        kind: AttentionKind::PermissionRef,
        blocking: true,
        ..item("blocking", "w1")
    };
    restored.enqueue(exempt).unwrap();
    restored
        .deliver_next(&context(&terminal), |delivery| {
            assert_eq!(
                (delivery.level, delivery.policy),
                (DeliveryLevel::Active, DeliveryPolicy::AuditedExemption)
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn notification_facts_are_independent_first_wins() {
    let mut outbox = NotificationOutbox::open(Journal::default()).unwrap();
    let mut inbox = Acknowledgements::default();
    outbox.enqueue(item("id", "w1")).unwrap();
    inbox.ack_inbox(kiana_session_core::work_protocol::commands::InboxAck {
        ids: vec!["id".into()],
        dedup_key: None,
        idempotency_key: None,
    });
    for (fact, at) in [
        (NotificationFact::Dismissed, 1),
        (NotificationFact::Acted, 2),
        (NotificationFact::Seen, 3),
    ] {
        let ack = NotifyAck {
            id: "id".into(),
            fact,
            idempotency_key: Some(fact.as_str().into()),
        };
        let request = NotificationOutbox::<Journal>::ack_request("request", &ack).unwrap();
        assert_eq!(request.method, "notify.ack");
        assert!(outbox.acknowledge(&ack, at).unwrap());
        assert!(!outbox.acknowledge(&ack, at + 100).unwrap());
        assert_eq!(
            outbox.get("id").unwrap().facts.unread(),
            fact != NotificationFact::Seen
        );
        assert_eq!(inbox.inbox_status("id"), (false, true));
    }
    let facts = &outbox.get("id").unwrap().facts;
    assert_eq!(
        (facts.dismissed_at_ms, facts.acted_at_ms, facts.seen_at_ms),
        (Some(1), Some(2), Some(3))
    );
}

#[test]
fn progress_merges_after_quiet_window_but_immediate_never_does() {
    let terminal = terminal();
    let mut outbox = NotificationOutbox::open(Journal::default()).unwrap();
    for (id, time, level) in [
        ("one", 0, DeliveryLevel::Inbox),
        ("two", 10_000, DeliveryLevel::Inbox),
        ("immediate", 0, DeliveryLevel::Immediate),
    ] {
        outbox
            .enqueue(OutboxItem {
                kind: AttentionKind::ProgressDigest,
                level,
                queued_at_ms: time,
                ..item(id, "w1")
            })
            .unwrap();
    }
    outbox
        .deliver_next(&context(&terminal), |delivery| {
            assert_eq!(delivery.ids, ["immediate"]);
            Ok(())
        })
        .unwrap();
    assert!(
        !outbox
            .deliver_next(
                &DeliveryContext {
                    now_ms: 39_999,
                    ..context(&terminal)
                },
                |_| unreachable!()
            )
            .unwrap()
    );
    outbox
        .deliver_next(
            &DeliveryContext {
                now_ms: 40_000,
                ..context(&terminal)
            },
            |delivery| {
                assert_eq!(delivery.ids, ["one", "two"]);
                Ok(())
            },
        )
        .unwrap();
}
