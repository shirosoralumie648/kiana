use kiana_interactive::workbench::core as workbench;

use std::cell::Cell;
use std::rc::Rc;

use futures::StreamExt;
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION,
    commands::{WorkCommand, WorkCommandRequest},
    envelope::Frame,
    errors::{ErrorCode, ProtocolError},
    foreground::{ForegroundSnapshot, ReplayEffect, RoutingStrategy},
    hello::Limits,
};
use serde_json::{Value, json};
use workbench::local_source::LocalForegroundSource;
use workbench::source::{ForegroundSource, SourceUpdate, request};
use workbench::store::{ConnectionState, Workbench, WorkbenchStore};

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../../protocol/fixtures/replay/",
            $name,
            ".jsonl"
        ))
    };
}

fn line(recording: &[u8], index: usize) -> Value {
    serde_json::from_slice(recording.split(|byte| *byte == b'\n').nth(index).unwrap()).unwrap()
}

async fn replay(source: &Workbench) -> Vec<ErrorCode> {
    let mut updates = source.subscribe();
    let mut errors = vec![];
    while let Some(event) = updates.next().await {
        if let Err(error) = source.apply_update(event, 100).await {
            errors.push(error.code);
        }
    }
    errors
}

fn workbench(fixture: &[u8], store: WorkbenchStore) -> Workbench {
    Workbench::new(
        Rc::new(LocalForegroundSource::from_jsonl(fixture)),
        store.shared(),
    )
}

#[tokio::test]
async fn replay_all_recorded_streams() {
    use ConnectionState::{AwaitingSnapshot, Current, ResyncRequired};
    use ErrorCode::{InvalidParams, LineTooLong, ResyncRequired as Resync};
    type Scenario<'a> = (&'a str, &'a [u8], ConnectionState, u64, &'a [ErrorCode]);
    let scenarios: &[Scenario<'_>] = &[
        ("normal", fixture!("normal"), Current, 5, &[]),
        ("out_of_order", fixture!("out_of_order"), Current, 5, &[]),
        ("unknown", fixture!("unknown"), Current, 2, &[]),
        ("heartbeat", fixture!("heartbeat"), Current, 5, &[]),
        ("dynamic", fixture!("dynamic"), Current, 5, &[]),
        ("gap", fixture!("gap"), Current, 5, &[Resync]),
        ("duplicate", fixture!("duplicate"), Current, 5, &[]),
        ("regression", fixture!("regression"), Current, 5, &[]),
        (
            "overflow_events",
            fixture!("overflow_events"),
            ResyncRequired,
            0,
            &[Resync],
        ),
        (
            "overflow_bytes",
            fixture!("overflow_bytes"),
            ResyncRequired,
            0,
            &[Resync],
        ),
        (
            "overflow_notice",
            fixture!("overflow_notice"),
            ResyncRequired,
            0,
            &[Resync],
        ),
        (
            "line_too_long",
            fixture!("line_too_long"),
            Current,
            5,
            &[LineTooLong],
        ),
        (
            "truncated",
            fixture!("truncated"),
            Current,
            0,
            &[InvalidParams],
        ),
        (
            "contract_mismatch",
            fixture!("contract_mismatch"),
            Current,
            5,
            &[],
        ),
        ("empty", b"", AwaitingSnapshot, 0, &[]),
    ];
    for &(name, input, state, seq, errors) in scenarios {
        let mut store = WorkbenchStore::default();
        store.expect_contract("w_01".into(), "contract_01".into());
        let bench = workbench(input, store);
        assert_eq!(replay(&bench).await, errors, "{name}");
        let store = bench.store.borrow();
        assert_eq!(store.connection(), state, "{name}");
        assert_eq!(store.last_seq(), seq, "{name}");
        if name != "empty" {
            let expected: Value = serde_json::from_str(
                &std::fs::read_to_string(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join(format!("../../protocol/fixtures/expected/{name}.json")),
                )
                .unwrap(),
            )
            .unwrap();
            let expected_state = match expected["state"].as_str().unwrap() {
                "current" => Current,
                "resnapshot_required" => ResyncRequired,
                "awaiting_snapshot" => AwaitingSnapshot,
                other => panic!("unexpected expected state `{other}` for `{name}`"),
            };
            assert_eq!(store.connection(), expected_state, "{name}");
            assert_eq!(
                serde_json::to_value(store.snapshot()).unwrap(),
                expected["snapshot"],
                "{name}"
            );
            assert_eq!(
                store.unknown_events(),
                expected["unknown_events"].as_u64().unwrap(),
                "{name}"
            );
            assert_eq!(
                store.unknown_fields(),
                expected["unknown_fields"].as_u64().unwrap(),
                "{name}"
            );
            assert_eq!(
                store.is_read_only("w_01"),
                expected["read_only"].as_bool().unwrap(),
                "{name}"
            );
        }
    }
}

#[tokio::test]
async fn replay_applies_five_variants_and_keeps_server_projection() {
    let bench = workbench(fixture!("normal"), WorkbenchStore::default());
    assert!(replay(&bench).await.is_empty());
    let store = bench.store.borrow();
    let snapshot = store.snapshot().unwrap();
    assert_eq!(store.timeline("w_01"), ["e_02"]);
    assert_eq!(snapshot.inbox_counts.unread, 0);
    assert!(store.inbox().rows()[0].item.read);
    assert!(!store.inbox().rows()[0].item.acknowledged);
    assert_eq!(
        snapshot.work_views[0].last_receipt_status,
        Some(kiana_session_core::work_protocol::foreground::ReceiptStatus::Partial.into())
    );
    assert_eq!(
        snapshot.focus,
        serde_json::from_value(
            line(fixture!("normal"), 1)["payload"]["events"][0]["payload"]["focus"].clone()
        )
        .unwrap()
    );
}

#[tokio::test]
async fn replay_uses_envelope_and_dynamic_types() {
    let raw = line(fixture!("dynamic"), 0);
    for field in kiana_session_core::work_protocol::envelope::EVENT_FIELDS {
        assert!(raw.get(field).is_some(), "{field}");
    }
    for field in ["seq", "watermark", "owner_epoch"] {
        assert!(raw[field].is_number(), "{field}");
    }
    let frame = Frame::decode(raw).unwrap();
    assert_eq!(
        frame,
        Frame::decode(serde_json::from_str(&frame.encode().unwrap()).unwrap()).unwrap()
    );
    let bench = workbench(fixture!("dynamic"), WorkbenchStore::default());
    assert!(replay(&bench).await.is_empty());
    let store = bench.store.borrow();
    let work = &store.snapshot().unwrap().work_views[0];
    assert_eq!(work.routing().strategy, RoutingStrategy::PmWorkers.into());
    assert!(work.local_repair.is_some());
    assert!(work.failure_event.is_some());
    assert!(work.deadlock_detected.is_some());
}

#[tokio::test]
async fn unknown_required_event_is_atomic_and_reloads_snapshot() {
    let initial = line(fixture!("normal"), 0);
    let mut delta = line(fixture!("normal"), 1);
    delta["payload"]["events"][4]["type"] = json!("future_required");
    delta["payload"]["events"][4]["required"] = json!(true);
    let mut store = WorkbenchStore::default();
    store.receive_frame(initial.clone(), 0).unwrap();
    assert_eq!(
        store.receive_frame(delta.clone(), 1).unwrap_err().code,
        ErrorCode::ResyncRequired
    );
    assert_eq!(store.last_seq(), 0);
    assert!(store.timeline("w_01").is_empty());
    assert_eq!(store.inbox().unread(), 0);

    let recovered = line(fixture!("gap"), 3);
    let recorded = [initial, delta, recovered]
        .iter()
        .map(kiana_json::js_object::stringify)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let bench = workbench(recorded.as_bytes(), WorkbenchStore::default());
    let mut stream = bench.subscribe();
    assert_eq!(
        bench
            .apply_update(stream.next().await.unwrap(), 0)
            .await
            .unwrap(),
        ReplayEffect::Applied
    );
    assert_eq!(
        bench
            .apply_update(stream.next().await.unwrap(), 1)
            .await
            .unwrap_err()
            .code,
        ErrorCode::ResyncRequired
    );
    assert_eq!(bench.store.borrow().connection(), ConnectionState::Current);
    assert_eq!(bench.store.borrow().last_seq(), 5);
    assert!(
        stream.next().await.is_none(),
        "the full snapshot was fetched immediately"
    );
}

#[test]
fn negotiated_limits_and_unsupported_schema_freeze_writes() {
    for limits in [
        Limits {
            max_line_bytes: 1024,
            ..Limits::default()
        },
        Limits {
            event_retention: kiana_session_core::work_protocol::hello::EventRetention {
                max_events: 4,
                ..Limits::default().event_retention
            },
            ..Limits::default()
        },
        Limits {
            delta_max_events: 4,
            ..Limits::default()
        },
    ] {
        let mut store = WorkbenchStore::new(limits);
        store.receive_frame(line(fixture!("normal"), 0), 0).unwrap();
        assert_eq!(
            store
                .receive_frame(line(fixture!("normal"), 1), 1)
                .unwrap_err()
                .code,
            ErrorCode::ResyncRequired
        );
        assert_eq!(store.last_seq(), 0);
        assert!(store.is_read_only("w_01"));
    }
    let mut initial = line(fixture!("normal"), 0);
    initial["schema_version"] = json!(SCHEMA_VERSION - 1);
    let mut store = WorkbenchStore::default();
    assert_eq!(
        store.receive_frame(initial, 0).unwrap_err().code,
        ErrorCode::UnsupportedSchema
    );
    assert!(store.is_read_only("w_01"));
}

fn rework(key: &str) -> kiana_session_core::work_protocol::envelope::Request {
    request(
        key,
        "work.command",
        &WorkCommandRequest {
            work_uid: "w_01".into(),
            command: WorkCommand::ReviewRequestChange,
            expected_revision: Some(4),
            expected_owner_epoch: None,
            expected_graph_rev: None,
            graph_hash: None,
            acceptance_key: None,
            expected_focus_epoch: None,
            expected_repair_generation: None,
            payload: json!({"reason": "fix"}),
            idempotency_key: key.into(),
        },
    )
    .unwrap()
}

#[tokio::test]
async fn disconnect_freezes_writes_and_reconnect_never_replays() {
    let initial: ForegroundSnapshot =
        serde_json::from_value(line(fixture!("normal"), 0)["payload"].clone()).unwrap();
    let calls = Rc::new(Cell::new(0));
    let source = Rc::new(
        LocalForegroundSource::in_memory(initial.clone()).with_commands({
            let calls = Rc::clone(&calls);
            move |_| {
                calls.set(calls.get() + 1);
                Ok(json!({"state":"held"}))
            }
        }),
    );
    let bench = Workbench::new(source.clone(), WorkbenchStore::default().shared());
    let mut updates = bench.subscribe();
    bench
        .apply_update(updates.next().await.unwrap(), 0)
        .await
        .unwrap();
    assert_eq!(
        bench.command(rework("once")).await.unwrap(),
        json!({"state":"held"})
    );
    let mut duplicate = rework("once");
    duplicate.id = "changed_transport_id".into();
    assert_eq!(bench.command(duplicate).await.unwrap()["state"], "held");
    let mut mismatch = rework("once");
    mismatch
        .params
        .insert("payload".into(), json!({"reason":"new"}));
    assert_eq!(
        bench.command(mismatch).await.unwrap_err().code,
        ErrorCode::IdempotencyMismatch
    );
    source.disconnect();
    bench
        .apply_update(updates.next().await.unwrap(), 1)
        .await
        .unwrap();
    assert_eq!(
        bench.store.borrow().connection(),
        ConnectionState::Disconnected { last_seq: 0 }
    );
    assert_eq!(
        bench.command(rework("offline")).await.unwrap_err().code,
        ErrorCode::CapabilityDenied
    );
    bench.reconnect().await.unwrap();
    assert_eq!(bench.store.borrow().snapshot(), Some(&initial));
    assert_eq!(calls.get(), 1);
    bench.command(rework("explicit-new")).await.unwrap();
    assert_eq!(calls.get(), 2);
    bench.cancel();
    assert!(source.cancellation_token().is_cancelled());
    assert!(updates.next().await.is_none());
}

struct PendingSource {
    delegate: LocalForegroundSource,
    calls: Rc<Cell<usize>>,
}

#[async_trait::async_trait(?Send)]
impl ForegroundSource for PendingSource {
    async fn snapshot(&self) -> Result<ForegroundSnapshot, ProtocolError> {
        self.delegate.snapshot().await
    }
    async fn read(
        &self,
        request: kiana_session_core::work_protocol::envelope::Request,
    ) -> Result<Value, ProtocolError> {
        self.delegate.read(request).await
    }
    async fn command(
        &self,
        _: kiana_session_core::work_protocol::envelope::Request,
    ) -> Result<Value, ProtocolError> {
        self.calls.set(self.calls.get() + 1);
        futures::future::pending().await
    }
    fn subscribe(&self) -> workbench::source::Subscription {
        self.delegate.subscribe()
    }
    fn cancellation_token(&self) -> tokio_util::sync::CancellationToken {
        self.delegate.cancellation_token()
    }
}

#[tokio::test]
async fn in_flight_write_disconnect_is_unconfirmed_on_a_local_set() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let calls = Rc::new(Cell::new(0));
            let initial =
                serde_json::from_value(line(fixture!("normal"), 0)["payload"].clone()).unwrap();
            let source = Rc::new(PendingSource {
                delegate: LocalForegroundSource::in_memory(initial),
                calls: calls.clone(),
            });
            let bench = Rc::new(Workbench::new(source, WorkbenchStore::default().shared()));
            bench.reload_snapshot().await.unwrap();
            let write = tokio::task::spawn_local({
                let bench = bench.clone();
                async move { bench.command(rework("pending")).await }
            });
            tokio::task::yield_now().await;
            assert_eq!(calls.get(), 1);
            bench
                .apply_update(Ok(SourceUpdate::Disconnected), 1)
                .await
                .unwrap();
            let error = write.await.unwrap().unwrap_err();
            assert_eq!(error.data.unwrap()["reason"], "write_unconfirmed");
            bench.reconnect().await.unwrap();
            assert!(bench.command(rework("pending")).await.is_err());
            assert_eq!(calls.get(), 1);
        })
        .await;
}
