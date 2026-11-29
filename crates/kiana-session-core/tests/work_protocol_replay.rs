use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use kiana_json::js_object::stringify;
use kiana_session_core::work_protocol::errors::ErrorCode;
use kiana_session_core::work_protocol::foreground::*;
use kiana_session_core::work_protocol::framing::{FramingParser, MAX_LINE_BYTES, encode_frame};
use kiana_session_core::work_protocol::hello::{
    MAX_DELTA_BYTES, MAX_DELTA_EVENTS, OFFLINE_AFTER_MS,
};
use kiana_session_core::work_protocol::{WireState, manifest};
use serde_json::{Value, json};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

fn count(unread: u32) -> Value {
    json!({"receipt":0,"failure":0,"needs_user":0,"approval":unread,"unread":unread})
}

fn work_view() -> Value {
    json!({
        "work_uid":"w_01","header_revision":4,"lifecycle":"Running",
        "run_terminal":{"state":"Running"},"last_receipt_status":null,
        "acceptance":{"verdict":"Unverified","gate_outcome":"StaySubmitted"},
        "budget_summary":{"used_micro_usd":10,"limit_micro_usd":100},
        "attention_summary":{"blocking":0,"open":0},"timeline_cursor":"e_00",
        "as_of_seq":0,"incomplete":false
    })
}

fn snapshot() -> Value {
    json!({
        "schema_version":3,"session_id":"s_01","watermark_seq":0,
        "focus":{"resolution":"none"},"candidates":[],"inbox_counts":count(0),
        "work_views":[work_view()],"incomplete":false
    })
}

fn event(name: &str, seq: u64, work: bool, payload: Value) -> Value {
    json!({
        "v":1,"schema_version":3,"kind":"event","type":name,
        "work_uid":if work {"w_01"} else {""},"contract_hash":if work {"contract_01"} else {""},
        "revision":0,"owner_epoch":0,"seq":seq,"watermark":seq,"origin":"srv",
        "ids":[],"invalidates":[],"evidence_refs":[],"payload":payload,"trace_id":"tr_replay"
    })
}

fn snapshot_frame(snapshot: Value) -> Value {
    event(
        "foreground.snapshot",
        snapshot["watermark_seq"].as_u64().unwrap(),
        false,
        snapshot,
    )
}

fn delta(from: u64, to: u64, events: Vec<Value>) -> Value {
    event(
        "foreground.delta",
        to,
        false,
        json!({"from_seq":from,"to_seq":to,"events":events}),
    )
}

fn lane_event(name: &str, seq: u64, work: &str, payload: Value) -> Value {
    let mut event = json!({
        "work_uid":work,"seq":seq,"at_ms":seq,
        "ids":[],"invalidates":[],"evidence_refs":[],"type":name,"payload":payload
    });
    if !work.is_empty() {
        event["contract_hash"] = json!("contract_01");
    }
    event
}

fn focus() -> Value {
    json!({
        "resolution":"applied","work_uid":"w_01","focus_epoch":1,
        "owner_client_id":"client_01","lease_expires_at_ms":600_000
    })
}

fn inbox_item(id: &str) -> Value {
    json!({
        "id":id,"work_uid":"w_01","kind":"approval","dedup_key":id,
        "message_key":"inbox.approval","message_args":[],"read":false,
        "acknowledged":false,"detail_id":"a_01"
    })
}

fn five_events(start: u64) -> Vec<Value> {
    let cursor = format!("e_{:02}", start + 2);
    let inbox = format!("i_{:02}", start + 3);
    vec![
        lane_event(
            "focus_changed",
            start + 1,
            "",
            json!({"focus":focus(),"candidates":[]}),
        ),
        lane_event(
            "entry_appended",
            start + 2,
            "w_01",
            json!({"entry_ids":[cursor],"timeline_cursor":cursor}),
        ),
        lane_event(
            "inbox_added",
            start + 3,
            "",
            json!({"item":inbox_item(&inbox),"counts":count(1)}),
        ),
        lane_event(
            "inbox_read",
            start + 4,
            "",
            json!({"id":inbox,"counts":count(0)}),
        ),
        lane_event(
            "receipt_status_changed",
            start + 5,
            "w_01",
            json!({"receipt_id":"r_01","status":"Partial"}),
        ),
    ]
}

fn final_snapshot(start: u64) -> Value {
    let mut state = snapshot();
    state["watermark_seq"] = json!(start + 5);
    state["focus"] = focus();
    state["work_views"][0]["timeline_cursor"] = json!(format!("e_{:02}", start + 2));
    state["work_views"][0]["last_receipt_status"] = json!("Partial");
    state["work_views"][0]["as_of_seq"] = json!(start + 5);
    state
}

fn expected(state: &str, snapshot: Option<Value>, errors: &[ErrorCode]) -> Value {
    json!({
        "state":state,"errors":errors,"unknown_events":0,"unknown_fields":0,
        "read_only":state != "current","snapshot":snapshot
    })
}

fn fixture_inputs(name: &str) -> (String, Value) {
    let initial = snapshot_frame(snapshot());
    let normal = delta(0, 5, five_events(0));
    let normal_expected = expected("current", Some(final_snapshot(0)), &[]);
    let resync = expected(
        "resnapshot_required",
        Some(snapshot()),
        &[ErrorCode::ResyncRequired],
    );
    let (frames, expected) = match name {
        "normal" => (vec![initial, normal], normal_expected),
        "duplicate" => {
            let mut sequence = five_events(0);
            sequence.insert(2, sequence[1].clone());
            (
                vec![initial, delta(0, 5, sequence), normal],
                normal_expected,
            )
        }
        "out_of_order" => {
            let mut sequence = five_events(0);
            sequence.reverse();
            (vec![initial, delta(0, 5, sequence)], normal_expected)
        }
        "regression" => (vec![initial, normal, delta(0, 2, vec![])], normal_expected),
        "gap" => (
            vec![
                initial,
                delta(3, 4, vec![]),
                normal,
                snapshot_frame(final_snapshot(0)),
            ],
            expected(
                "current",
                Some(final_snapshot(0)),
                &[ErrorCode::ResyncRequired],
            ),
        ),
        "overflow_events" => (
            vec![
                initial,
                delta(
                    0,
                    MAX_DELTA_EVENTS as u64 + 1,
                    (1..=MAX_DELTA_EVENTS as u64 + 1)
                        .map(|seq| lane_event("future", seq, "", Value::Null))
                        .collect(),
                ),
            ],
            resync,
        ),
        "overflow_bytes" => (
            vec![
                initial,
                delta(
                    0,
                    1,
                    vec![lane_event(
                        "future",
                        1,
                        "",
                        json!("x".repeat(MAX_DELTA_BYTES)),
                    )],
                ),
            ],
            resync,
        ),
        "overflow_notice" => (
            vec![
                initial,
                event(
                    "overflow",
                    0,
                    false,
                    json!({"dropped_from_seq":1,"resnapshot_required":true,"snapshot_ref":"s_01"}),
                ),
                normal,
            ],
            resync,
        ),
        "truncated" => {
            let mut lines = encode_frame(&initial).unwrap();
            lines.push_str(&stringify(&normal)[..80]);
            return (
                lines,
                expected("current", Some(snapshot()), &[ErrorCode::InvalidParams]),
            );
        }
        "line_too_long" => {
            let mut lines = encode_frame(&initial).unwrap();
            lines.push_str(&stringify(&json!({"ignored":"x".repeat(MAX_LINE_BYTES)})));
            lines.push('\n');
            lines.push_str(&encode_frame(&normal).unwrap());
            return (
                lines,
                expected(
                    "current",
                    Some(final_snapshot(0)),
                    &[ErrorCode::LineTooLong],
                ),
            );
        }
        "unknown" => {
            let mut state = snapshot();
            state["work_views"][0]["lifecycle"] = json!("FutureLifecycle");
            state["work_views"][0]["acceptance"]["verdict"] = json!("FutureVerdict");
            state["work_views"][0]["acceptance"]["gate_outcome"] = json!("FutureGate");
            let mut future = state.clone();
            future["new_snapshot_field"] = json!(true);
            future["work_views"][0]["new_work_field"] = json!("extension");
            let mut future_delta = lane_event("future_delta", 2, "w_01", json!({"free":true}));
            future_delta["new_event_field"] = json!("extension");
            state["work_views"][0]["incomplete"] = json!(true);
            state["watermark_seq"] = json!(2);
            let mut expected = expected("current", Some(state), &[]);
            expected["unknown_events"] = json!(2);
            expected["unknown_fields"] = json!(3);
            expected["read_only"] = json!(true);
            (
                vec![
                    snapshot_frame(future),
                    event("future.top_level", 1, false, json!({"free":true})),
                    delta(1, 2, vec![future_delta]),
                ],
                expected,
            )
        }
        "contract_mismatch" => {
            let mut incompatible = five_events(0).remove(4);
            incompatible["contract_hash"] = json!("contract_02");
            let mut state = snapshot();
            state["watermark_seq"] = json!(5);
            let mut expected = expected("current", Some(state), &[]);
            expected["read_only"] = json!(true);
            (vec![initial, delta(0, 5, vec![incompatible])], expected)
        }
        "dynamic" => {
            let routing = json!({"strategy":"PmWorkers","fallback_reason":null});
            let repair = json!({"scope":["node_02"],"generation":2});
            let deadlock = json!({"wait_for_cycle":[{"waiting_on":"w_02","blocked":"w_01"},{"waiting_on":"w_01","blocked":"w_02"}]});
            let failure = json!({"probe_id":"probe_1","observed_at_ms":3,"message_key":"failure.probe_detected","message_args":[],"evidence_refs":["ev_01"]});
            let conflict = json!({
                "verdict":"SpecTestConflict","gate_outcome":"SpecTestConflict","spec_test_conflict":{
                    "frozen_clause_refs":["clause_01"],"reproduction_evidence_refs":["ev_01"]
                }
            });
            let mut view = work_view();
            view["acceptance"] = conflict;
            view["routing"] = routing.clone();
            view["local_repair"] = repair.clone();
            view["deadlock_detected"] = deadlock.clone();
            view["failure_event"] = failure.clone();
            view["as_of_seq"] = json!(5);
            let append = lane_event(
                "entry_appended",
                5,
                "w_01",
                json!({"entry_ids":["e_00"],"timeline_cursor":"e_00","work_view":view}),
            );
            let mut state = snapshot();
            state["work_views"][0] = view;
            state["watermark_seq"] = json!(5);
            (
                vec![
                    initial,
                    event("work.routing_changed", 1, true, routing),
                    event("work.local_repair", 2, true, repair),
                    event("work.deadlock_detected", 3, true, deadlock),
                    event("work.failure_event", 4, true, failure),
                    delta(0, 5, vec![append]),
                ],
                expected("current", Some(state), &[]),
            )
        }
        "heartbeat" => (
            vec![
                initial,
                event(
                    "server.connected",
                    45,
                    false,
                    json!({"last_seq":45,"server_time_ms":0}),
                ),
                event(
                    "server.heartbeat",
                    51,
                    false,
                    json!({"last_seq":51,"server_time_ms":15_000}),
                ),
                normal,
            ],
            normal_expected,
        ),
        _ => panic!("unknown fixture {name}"),
    };
    (
        frames
            .iter()
            .map(|frame| encode_frame(frame).unwrap())
            .collect(),
        expected,
    )
}

fn replay(input: &[u8]) -> Value {
    let mut parser = FramingParser::default();
    let mut replay = ForegroundReplay::default();
    replay.expect_contract("w_01".into(), "contract_01".into());
    let mut errors = Vec::new();
    for (index, input) in input.chunks(4093).enumerate() {
        for frame in parser.push(input) {
            let result = frame.and_then(|frame| replay.receive_frame(frame, index as u64));
            if let Err(error) = result {
                errors.push(error);
            }
        }
    }
    errors.extend(parser.finish().err());
    json!({
        "state":replay.state(),"errors":errors,"unknown_events":replay.unknown_event_count,
        "unknown_fields":replay.unknown_field_count,"read_only":replay.is_read_only("w_01"),
        "snapshot":replay.snapshot()
    })
}

#[test]
fn replay_all_jsonl_fixtures() {
    let fixtures = manifest()["fixtures"].as_object().unwrap();
    let generate = std::env::var_os("KIANA_REGENERATE_PROTOCOL").is_some();
    let directory = root();
    for (name, fixture) in fixtures {
        assert_eq!(fixture["since"], 3);
        assert!(!fixture["description"].as_str().unwrap().is_empty());
        let input_path = directory.join(fixture["input"].as_str().unwrap());
        let expected_path = directory.join(fixture["expected"].as_str().unwrap());
        let (expected_input, expected) = fixture_inputs(name);
        let expected_bytes = format!("{}\n", stringify(&expected));
        if generate {
            fs::write(&input_path, &expected_input).unwrap();
            fs::write(&expected_path, &expected_bytes).unwrap();
        }
        let input = fs::read(input_path).unwrap();
        assert_eq!(input, expected_input.as_bytes(), "{name} input");
        let golden = fs::read_to_string(expected_path).unwrap();
        assert_eq!(golden, expected_bytes, "{name} outcome");
        let actual = format!("{}\n", stringify(&replay(&input)));
        assert_eq!(actual, golden, "{name}");
    }
    let committed: BTreeSet<_> = fs::read_dir(directory.join("fixtures/replay"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let listed = fixtures
        .values()
        .map(|fixture| directory.join(fixture["input"].as_str().unwrap()))
        .collect();
    assert_eq!(committed, listed);
}

fn deserialize<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

#[test]
fn snapshot_delta_convergence_200_events() {
    let mut replay = ForegroundReplay::default();
    let mut expected = ForegroundReplay::default();
    replay.install_snapshot(deserialize(snapshot())).unwrap();
    let all: Vec<_> = (0..40).flat_map(|index| five_events(index * 5)).collect();
    assert_eq!(all.len(), 200);
    let delta: ForegroundDelta = deserialize(delta(0, 200, all)["payload"].clone());
    assert_eq!(replay.apply_delta(delta), Ok(ReplayEffect::Applied));
    expected
        .install_snapshot(deserialize(final_snapshot(195)))
        .unwrap();
    assert_eq!(
        encode_frame(expected.snapshot().unwrap()),
        encode_frame(replay.snapshot().unwrap())
    );
    assert_eq!(replay.inbox().len(), 40);
    assert!(
        replay
            .inbox()
            .iter()
            .all(|item| item.read && !item.acknowledged)
    );
}

#[test]
fn delta_coalescing_preserves_refs_and_fact_barriers() {
    let entry = |seq, work, time, ids: &[&str]| {
        let mut value = lane_event(
            "entry_appended",
            seq,
            work,
            json!({"entry_ids":ids,"timeline_cursor":format!("e_{seq}")}),
        );
        value["at_ms"] = json!(time);
        value["ids"] = json!(ids);
        value["invalidates"] = json!(ids);
        value["evidence_refs"] = json!(ids);
        value
    };
    let fact = five_events(2).remove(0);
    let sequence = vec![
        entry(1, "w_01", 1, &["a", "b"]),
        entry(2, "w_01", 2, &["b", "c"]),
        fact.clone(),
        entry(4, "w_01", 3, &["d"]),
        entry(5, "w_02", 4, &["e"]),
        entry(6, "w_02", COALESCE_WINDOW_MS + 5, &["f"]),
    ];
    let mut delta: ForegroundDelta = deserialize(delta(0, 6, sequence)["payload"].clone());
    coalesce_entries(&mut delta).unwrap();
    assert_eq!(delta.events.len(), 5);
    let first = &delta.events[0];
    assert_eq!(first.seq, 2);
    assert_eq!(first.payload["timeline_cursor"], "e_2");
    for refs in [&first.ids, &first.invalidates, &first.evidence_refs] {
        assert_eq!(refs, &["a", "b", "c"]);
    }
    assert_eq!(first.payload["entry_ids"], json!(["a", "b", "c"]));
    assert_eq!(serde_json::to_value(&delta.events[1]).unwrap(), fact);

    let events: Vec<_> = (1..=COALESCE_MAX_ENTRIES + 1)
        .map(|i| deserialize(entry(i as u64, "w_01", i as u64, &["id"])))
        .collect();
    delta.events = events;
    coalesce_entries(&mut delta).unwrap();
    assert_eq!(delta.events.len(), 2);
}

#[test]
fn malformed_delta_is_atomic_and_recovery_requires_snapshot() {
    let mut replay = ForegroundReplay::default();
    let delta_frame = delta(0, 5, five_events(0));
    assert_eq!(
        replay.receive(deserialize(delta_frame.clone()), 1),
        Ok(ReplayEffect::Ignored)
    );
    replay.install_snapshot(deserialize(snapshot())).unwrap();
    let mut malformed = delta_frame.clone();
    malformed["payload"]["events"][3]["payload"] = json!({});
    assert_eq!(
        replay.receive(deserialize(malformed), 2),
        Err(ErrorCode::InvalidParams)
    );
    assert_eq!(replay.snapshot().unwrap().watermark_seq, 0);
    assert_eq!(replay.lane_seq("w_01"), None);
    assert!(replay.inbox().is_empty());
    assert_eq!(replay.snapshot().unwrap().focus, FocusResolution::None);
    replay.disconnected();
    assert_eq!(replay.state(), ReplayState::Offline);
    assert!(replay.is_read_only("w_01"));
    replay.reconnected(3);
    assert_eq!(
        replay.receive(deserialize(delta_frame), 4),
        Ok(ReplayEffect::Ignored)
    );
    assert_eq!(replay.state(), ReplayState::AwaitingSnapshot);
    assert_eq!(WriteState::Held.after_disconnect(), WriteState::Unknown);
}

use kiana_session_core::work_protocol::commands::WriteState;

#[test]
fn unknown_receipt_state_and_heartbeat_do_not_imply_success() {
    let mut replay = ForegroundReplay::default();
    let mut view = snapshot();
    view["work_views"][0]["last_receipt_status"] = json!("FutureCompletion");
    replay
        .receive(deserialize(snapshot_frame(view)), 0)
        .unwrap();
    let heartbeat = event(
        "server.heartbeat",
        999,
        false,
        json!({"last_seq":999,"server_time_ms":1}),
    );
    assert_eq!(
        replay.receive(deserialize(heartbeat), 15_000),
        Ok(ReplayEffect::Heartbeat)
    );
    let snapshot = replay.snapshot().unwrap();
    assert_eq!(snapshot.watermark_seq, 0);
    assert_eq!(
        snapshot.work_views[0].last_receipt_status,
        Some(WireState::UnsupportedState("FutureCompletion".into()))
    );
    assert_eq!(
        snapshot.work_views[0]
            .last_receipt_status
            .as_ref()
            .unwrap()
            .unsupported_label_key(),
        Some("state.unsupported")
    );
    assert!(snapshot.work_views[0].incomplete);
    assert!(replay.check_liveness(15_000 + OFFLINE_AFTER_MS - 1));
    assert!(!replay.check_liveness(15_000 + OFFLINE_AFTER_MS));
}

#[test]
fn lanes_order_cross_work_and_dedupe_by_work_and_seq() {
    let mut replay = ForegroundReplay::default();
    let mut baseline = snapshot();
    let mut second = work_view();
    second["work_uid"] = json!("w_02");
    baseline["work_views"].as_array_mut().unwrap().push(second);
    replay.install_snapshot(deserialize(baseline)).unwrap();
    let events = vec![
        lane_event(
            "receipt_status_changed",
            2,
            "w_01",
            json!({"receipt_id":"r","status":"Completed"}),
        ),
        lane_event(
            "receipt_status_changed",
            1,
            "w_01",
            json!({"receipt_id":"r","status":"Partial"}),
        ),
        lane_event(
            "receipt_status_changed",
            1,
            "w_02",
            json!({"receipt_id":"r","status":"Failed"}),
        ),
    ];
    replay.receive(deserialize(delta(0, 2, events)), 1).unwrap();
    let state = replay.snapshot().unwrap();
    assert_eq!(
        state.work_views[0].last_receipt_status,
        Some(ReceiptStatus::Completed.into())
    );
    assert_eq!(
        state.work_views[1].last_receipt_status,
        Some(ReceiptStatus::Failed.into())
    );
    assert_eq!(replay.lane_seq("w_01"), Some(2));
    assert_eq!(replay.lane_seq("w_02"), Some(1));
    let stale = lane_event(
        "receipt_status_changed",
        1,
        "w_01",
        json!({"receipt_id":"r","status":"Failed"}),
    );
    replay
        .receive(deserialize(delta(2, 3, vec![stale])), 2)
        .unwrap();
    assert_eq!(
        replay.snapshot().unwrap().work_views[0].last_receipt_status,
        Some(ReceiptStatus::Completed.into())
    );
    assert_eq!(replay.lane_seq("w_01"), Some(2));
}

#[test]
fn future_focus_resolution_and_schema_remain_read_only() {
    let mut replay = ForegroundReplay::default();
    let mut future = snapshot();
    future["schema_version"] = json!(4);
    future["focus"] = json!({"resolution":"future_focus"});
    let mut frame = snapshot_frame(future);
    frame["schema_version"] = json!(4);
    replay.receive_frame(frame, 1).unwrap();
    let snapshot = replay.snapshot().unwrap();
    assert_eq!(
        snapshot.focus,
        FocusResolution::UnsupportedState("future_focus".into())
    );
    assert!(snapshot.incomplete);
    assert!(replay.is_read_only("w_01"));
}

#[test]
fn malformed_dynamic_payload_does_not_consume_its_sequence() {
    let mut replay = ForegroundReplay::default();
    replay.install_snapshot(deserialize(snapshot())).unwrap();
    let malformed = event("work.local_repair", 1, true, json!({"scope":["node_01"]}));
    assert_eq!(
        replay.receive_frame(malformed, 1),
        Err(ErrorCode::InvalidParams)
    );
    assert_eq!(replay.lane_seq("w_01"), None);
    let repaired = event(
        "work.local_repair",
        1,
        true,
        json!({"scope":["node_01"],"generation":1}),
    );
    assert_eq!(replay.receive_frame(repaired, 2), Ok(ReplayEffect::Applied));
    assert_eq!(replay.lane_seq("w_01"), Some(1));
    let view = &replay.snapshot().unwrap().work_views[0];
    assert_eq!(view.local_repair.as_ref().unwrap().generation, 1);
}
