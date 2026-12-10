use std::time::{Duration, Instant};

use kiana_server::v3_control::{
    fanout::{Fanout, snapshot_event},
    traits::Fact,
};
use kiana_session_core::work_protocol::{
    foreground::ForegroundSnapshot,
    framing::{FramingParser, MAX_LINE_BYTES, encode_display_frame},
    hello::Limits,
    manifest,
    partitions::WorkHeader,
    sanitize::{has_no_color_fields, message_key, sanitize_text},
};
use serde_json::{Value, json};

fn work(uid: &str) -> WorkHeader {
    serde_json::from_value(json!({
        "work_uid":uid,"revision":1,"owner_epoch":1,"contract_hash":"contract","lifecycle":"Open","reference":uid,
        "goal_contract":{"objective":"objective","intent_revision":0,"must_not":[]},
    })).unwrap()
}

fn delta(id: u64) -> Fact {
    Fact {
        event_type: "entry_appended",
        work: Some(work("w")),
        payload: json!({"ids":[format!("e{id}")],"invalidates":[format!("i{id}")],
            "evidence_refs":[format!("r{id}")],"entry_ids":[format!("e{id}")],"timeline_cursor":format!("e{id}"),"work_view":null}),
    }
}

fn fact() -> Fact {
    Fact {
        event_type: "config.changed",
        work: None,
        payload: json!({"scope":"local","key":"auto_retry","version":1}),
    }
}

#[test]
fn malicious_wire_cases_strip_controls_and_credentials() {
    let inputs = [
        ("a\x1b[31mred\x1b[0m!", "ared!"),
        ("a\x1b]52;c;hidden\x07b", "ab"),
        ("a\u{202e}spoof\u{2069}b", "aspoofb"),
        (
            "a sk-aabbccddeeff001122 ksh:a:b password=hidden b",
            "a [redacted] [redacted] [redacted] b",
        ),
    ];
    for (input, expected) in inputs {
        assert_eq!(sanitize_text(input, &[]), expected);
        let frame = encode_display_frame(&json!({"v":1,"display":input,"token":"test-secret","color":"red","summary":"test-secret"}), &["test-secret"]).unwrap();
        for forbidden in [
            "test-secret",
            "hidden",
            "\\u001b",
            "\u{202e}",
            "ksh:",
            "\"color\"",
            "\"token\"",
        ] {
            assert!(!frame.contains(forbidden), "{forbidden}: {frame}");
        }
        let parsed: Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(parsed["display"], expected);
        assert!(has_no_color_fields(&parsed));
    }
}

#[test]
fn manifest_enums_have_message_keys_and_no_color_fields() {
    for (name, variants) in manifest()["enums"].as_object().unwrap() {
        for variant in variants.as_array().unwrap() {
            let variant = variant.as_str().unwrap();
            assert_ne!(
                message_key(name, variant),
                "state.unsupported",
                "{name}.{variant}"
            );
        }
    }
    assert!(has_no_color_fields(&json!(snapshot_event(&snapshot(1)))));
}

#[test]
fn fanout_coalesces_one_lane_and_reports_fact_overflow() {
    let bus = Fanout::new(Limits::default().event_retention);
    let slow = bus.subscribe("slow", 1, 0, 0).unwrap();
    let fast = bus.subscribe("fast", 2, 0, 0).unwrap();
    for index in 0..20 {
        bus.publish(delta(index), "srv", "trace", index).unwrap();
    }
    let merged = fast.try_recv().unwrap();
    assert_eq!(merged.payload["events"].as_array().unwrap().len(), 20);
    assert_eq!(merged.payload["from_seq"], 0);
    assert_eq!(merged.payload["to_seq"], 20);
    bus.publish(delta(20), "srv", "trace", 20).unwrap();
    assert_eq!(fast.try_recv().unwrap().seq, 21);
    assert_eq!(slow.stats().dropped_delta_count, 21);
    let overflow = slow.try_recv().unwrap();
    assert_eq!(overflow.event_type, "overflow");
    assert_eq!(overflow.payload["dropped_from_seq"], 1);
    assert_eq!(overflow.payload["resnapshot_required"], true);
    assert!(slow.stats().paused);
    bus.publish(fact(), "srv", "trace", 21).unwrap();
    assert_eq!(fast.try_recv().unwrap().seq, 22);
    bus.publish(fact(), "srv", "trace", 22).unwrap();
    assert_eq!(fast.try_recv().unwrap().seq, 23);
    assert!(slow.try_recv().is_none());
    let heartbeat = bus.heartbeat(15_000);
    assert_eq!(heartbeat.seq, bus.watermark());
    assert_eq!(heartbeat.payload["server_time_ms"], 15_000);
    bus.resnapshot("slow", bus.watermark(), 23);
    bus.publish(fact(), "srv", "trace", 23).unwrap();
    assert_eq!(slow.try_recv().unwrap().seq, 24);
    assert!(!slow.stats().paused);
}

#[test]
fn fanout_requires_resnapshot_before_delivering_a_fact_after_a_pending_delta() {
    let bus = Fanout::new(Limits::default().event_retention);
    let client = bus.subscribe("slow", 1, 0, 0).unwrap();
    bus.publish(delta(0), "srv", "trace", 0).unwrap();
    bus.publish(fact(), "srv", "trace", 1).unwrap();

    let overflow = client.try_recv().unwrap();
    assert_eq!(overflow.event_type, "overflow");
    assert_eq!(overflow.payload["dropped_from_seq"], 1);
    assert!(client.stats().paused);
    bus.resnapshot("slow", 1, 1);
    assert_eq!(client.try_recv().unwrap().seq, 2);
    assert!(!client.stats().paused);
}

#[test]
fn fanout_resnapshot_keeps_clients_paused_when_retained_history_has_a_gap() {
    let mut retention = Limits::default().event_retention;
    retention.max_age_ms = 2;
    let bus = Fanout::new(retention);
    let client = bus.subscribe("slow", 1, 0, 0).unwrap();
    bus.publish(fact(), "srv", "trace", 0).unwrap();
    bus.publish(fact(), "srv", "trace", 1).unwrap();
    assert_eq!(client.try_recv().unwrap().event_type, "overflow");

    bus.resnapshot("slow", 0, 3);
    let overflow = client.try_recv().unwrap();
    assert_eq!(overflow.event_type, "overflow");
    assert_eq!(overflow.payload["dropped_from_seq"], 1);
    assert!(client.stats().paused);

    bus.resnapshot("slow", 2, 3);
    bus.publish(fact(), "srv", "trace", 4).unwrap();
    assert_eq!(client.try_recv().unwrap().seq, 3);
    assert!(!client.stats().paused);
}

fn snapshot(works: usize) -> ForegroundSnapshot {
    let works: Vec<_> = (0..works).map(|index| json!({
        "work_uid":format!("w{index}"),"header_revision":1,"lifecycle":"Open","run_terminal":{"state":"Pending"},
        "last_receipt_status":null,"acceptance":{"verdict":null,"gate_outcome":null},"budget_summary":{"used_micro_usd":0,"limit_micro_usd":null},
        "attention_summary":{"blocking":0,"open":0},"timeline_cursor":"","as_of_seq":0,"incomplete":false,
    })).collect();
    serde_json::from_value(json!({
        "schema_version":3,"session_id":"fixture","watermark_seq":0,"focus":{"resolution":"none"},
        "candidates":[],"work_views":works,"inbox_counts":{"receipt":0,"failure":0,"needs_user":0,"approval":0,"unread":0},"incomplete":false,
    })).unwrap()
}

fn p95(mut measure: impl FnMut()) -> Duration {
    for _ in 0..5 {
        measure();
    }
    let mut measurements: Vec<_> = (0..50)
        .map(|_| {
            let start = Instant::now();
            measure();
            start.elapsed()
        })
        .collect();
    measurements.sort();
    measurements[47]
}

#[test]
fn protocol_perf_smoke_measures_parse_snapshot_and_four_client_fanout() {
    let mut input = b"{\"v\":1,\"id\":\"perf\"".to_vec();
    input.resize(MAX_LINE_BYTES - 1, b' ');
    input.extend(b"}\n");
    let parse = p95(|| {
        let mut parser = FramingParser::default();
        assert!(parser.push(&input).pop().unwrap().is_ok());
    });
    let snapshot_time = p95(|| {
        let frame = snapshot_event(&snapshot(200));
        assert!(encode_display_frame(&frame, &[]).unwrap().len() < MAX_LINE_BYTES);
    });
    let bus = Fanout::new(Limits::default().event_retention);
    let clients: Vec<_> = (0..4)
        .map(|i| bus.subscribe(&i.to_string(), 8, 0, 0).unwrap())
        .collect();
    let fanout = p95(|| {
        let seq = bus.publish(fact(), "srv", "trace", 0).unwrap();
        for client in clients.iter().take(3) {
            assert_eq!(client.try_recv().unwrap().seq, seq);
        }
    });
    assert!(clients[3].stats().paused);
    // A debug-profile smoke test allows for shared runners and scheduler noise.
    assert!(parse < Duration::from_millis(500), "{parse:?}");
    assert!(
        snapshot_time < Duration::from_millis(200),
        "{snapshot_time:?}"
    );
    assert!(fanout < Duration::from_millis(20), "{fanout:?}");
}
