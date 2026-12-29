//! `phone_remote` 的跨模块回归：信封序号绑定、48 KiB 上限、快照分片、线格式和二维码。
//!
//! 这些模块是 crate 私有实现，用 `#[path]` 把源文件直接编进测试。

#[path = "../src/phone_remote/mod.rs"]
mod phone_remote;

use phone_remote::e2ee::{self, Direction, MAX_CIPHERTEXT_BYTES, PairingKey};
use phone_remote::gate::{
    CommandGate, PENDING_LIMIT, REPLAY_BYTES, REPLAY_LIMIT, ReplayBuffer, SEEN_LIMIT,
    phone_approval_allowed,
};
use phone_remote::state;
use phone_remote::wire::{self, Incoming, PhoneApproval, PhoneCommand};
use serde_json::json;

#[test]
fn e2ee_seal_open_round_trip_binds_seq() {
    let pairing = PairingKey::for_test([6; 32]);
    let direction = Direction::DesktopToPhone;
    let (bob_secret, bob_public) = e2ee::generate().unwrap();
    let envelope = e2ee::seal(&pairing, &bob_public, direction, "pair-1", 7, b"hello").unwrap();
    assert_eq!(envelope.aad_seq, 7);
    assert_eq!(
        e2ee::open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "pair-1",
            7,
            &envelope
        )
        .unwrap(),
        b"hello"
    );
    assert!(
        e2ee::open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "pair-1",
            8,
            &envelope
        )
        .is_err()
    );
    assert!(
        e2ee::open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "pair-2",
            7,
            &envelope
        )
        .is_err()
    );
}

#[test]
fn e2ee_enforces_the_ciphertext_cap() {
    let pairing = PairingKey::for_test([6; 32]);
    let direction = Direction::DesktopToPhone;
    let (bob_secret, bob_public) = e2ee::generate().unwrap();
    let largest = vec![7u8; MAX_CIPHERTEXT_BYTES - 16];
    let envelope = e2ee::seal(&pairing, &bob_public, direction, "p", 1, &largest).unwrap();
    assert_eq!(
        e2ee::open(
            &bob_secret,
            &bob_public,
            &pairing,
            direction,
            "p",
            1,
            &envelope
        )
        .unwrap(),
        largest
    );
    assert!(
        e2ee::seal(
            &pairing,
            &bob_public,
            direction,
            "p",
            1,
            &vec![7u8; MAX_CIPHERTEXT_BYTES]
        )
        .is_err()
    );
}

#[test]
fn snapshot_parts_split_by_bytes_and_rejoin() {
    let mut doc = state::empty_doc();
    doc["messages"] = json!([{"role": "user", "text": "汉".repeat(30_000)}]);
    let text = kiana_json::stringify_native(&doc);
    let parts = state::snapshot_parts(&doc, "big");
    assert!(parts.len() > 1 && parts.len() <= 64);
    let joined: String = parts
        .iter()
        .map(|part| part["data"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(joined, text);
    for part in &parts {
        let data = part["data"].as_str().unwrap_or("");
        assert!(data.len() <= state::SNAPSHOT_CHUNK_BYTES.max(text.len().div_ceil(64)));
    }
}

#[test]
fn diff_keeps_only_changed_fields() {
    let mut a = state::empty_doc();
    let b = state::empty_doc();
    assert!(state::diff(&a, &b).is_none());
    a["state"] = json!("busy");
    let patch = state::diff(&b, &a).unwrap();
    assert_eq!(patch, json!({"state": "busy"}));
}

#[test]
fn wire_parses_control_frames_and_commands() {
    assert!(matches!(
        wire::parse("{\"t\":\"revoked\"}"),
        Incoming::Revoked
    ));
    assert!(matches!(
        wire::parse("{\"t\":\"offline\"}"),
        Incoming::Offline
    ));
    assert!(matches!(
        wire::parse("{\"t\":\"resync\"}"),
        Incoming::Resync { .. }
    ));
    assert!(matches!(wire::parse("{\"t\":\"pong\"}"), Incoming::Pong));
    assert!(matches!(wire::parse("not json"), Incoming::Other));

    assert_eq!(
        wire::parse_command(r#"{"type":"send","text":"你好"}"#.as_bytes()),
        Some(PhoneCommand::Send("你好".into()))
    );
    assert_eq!(
        wire::parse_command(br#"{"type":"approve","approval_id":"a1","decision":"allow_ticket"}"#),
        Some(PhoneCommand::Approve {
            approval_id: "a1".into(),
            choice: PhoneApproval::Ticket,
        })
    );
    assert_eq!(
        wire::parse_command(
            r#"{"type":"approve","approval_id":"a1","decision":"deny","reason":"不要"}"#.as_bytes()
        ),
        Some(PhoneCommand::Approve {
            approval_id: "a1".into(),
            choice: PhoneApproval::Deny {
                reason: "不要".into()
            },
        })
    );
    assert_eq!(
        wire::parse_command(br#"{"type":"stop"}"#),
        Some(PhoneCommand::Stop)
    );
    assert_eq!(
        wire::parse_command(br#"{"type":"approve","approval_id":"a1","decision":"yes"}"#),
        None
    );
}

#[test]
fn event_frame_carries_the_bound_seq() {
    let pairing = PairingKey::for_test([6; 32]);
    let (_, peer) = e2ee::generate().unwrap();
    let envelope = e2ee::seal(&pairing, &peer, Direction::DesktopToPhone, "p", 1, b"x").unwrap();
    let frame = wire::event_frame("p", 1, "snapshot", &envelope);
    let value: serde_json::Value = kiana_json::parse(&frame).unwrap();
    assert_eq!(value["t"], json!("event"));
    assert_eq!(value["seq"], json!(1));
    assert_eq!(value["kind"], json!("snapshot"));
    assert_eq!(value["envelope"]["aad_seq"], json!(1));
}

#[test]
fn qr_render_lines_are_rectangular() {
    let lines = phone_remote::qr::render("https://kiana.example/phone#t=abc").unwrap();
    assert!(!lines.is_empty());
    let width = lines[0].chars().count();
    assert!(lines.iter().all(|line| line.chars().count() == width));
}

#[test]
fn qr_render_fixed_url_matrix() {
    let token = "A".repeat(43);
    let matrix = [
        ("https://kiana.example/phone#t=abc".to_string(), 19),
        (format!("https://kiana.example/phone#t={token}"), 21),
        (format!("http://127.0.0.1:8787/phone#t={token}"), 21),
        (format!("https://example.test/sub/path/phone#t={token}"), 23),
        (
            format!("https://kiana.example/phone#t={}", "x".repeat(64)),
            23,
        ),
    ];
    for (url, lines) in &matrix {
        let rendered = phone_remote::qr::render(url).unwrap();
        assert_eq!(rendered.len(), *lines, "line count for {url}");
        let width = rendered[0].chars().count();
        assert_eq!(width, *lines * 2 - 1, "two modules per line for {url}");
        assert!(rendered.iter().all(|line| line.chars().count() == width));
        assert_eq!(rendered, phone_remote::qr::render(url).unwrap());
    }
    assert!(phone_remote::qr::render(&"a".repeat(400)).is_none());
}

#[test]
fn command_gate_releases_in_order_and_dedups_client_ids() {
    let mut gate: CommandGate<&'static str> = CommandGate::new();
    assert_eq!(gate.last(), 0);

    let first = gate.accept(1, "c1", "send", "one");
    assert_eq!(first.ack, Some(1));
    assert_eq!(first.ready.len(), 1);
    assert_eq!(first.ready[0].0, 1);

    let repeated = gate.accept(1, "c1", "send", "one");
    assert!(repeated.ready.is_empty());
    assert_eq!(repeated.ack, Some(1));

    let gap = gate.accept(3, "c3", "send", "three");
    assert!(gap.ready.is_empty());
    assert_eq!(gap.ack, None);

    let fill = gate.accept(2, "c2", "send", "two");
    assert_eq!(fill.ack, Some(3));
    assert_eq!(
        fill.ready.iter().map(|item| item.0).collect::<Vec<_>>(),
        vec![2, 3]
    );

    let dup = gate.accept(4, "c1", "send", "again");
    assert!(
        dup.ready.is_empty(),
        "a repeated client_id is not executed again"
    );
    assert_eq!(dup.ack, Some(4));
    assert_eq!(gate.last(), 4);
}

#[test]
fn command_gate_bounds_pending_and_seen() {
    let mut gate: CommandGate<u32> = CommandGate::new();
    for seq in 2..2 + PENDING_LIMIT as u64 {
        assert!(
            gate.accept(seq, &format!("p{seq}"), "send", seq as u32)
                .ready
                .is_empty()
        );
    }
    assert!(
        gate.accept(2 + PENDING_LIMIT as u64, "overflow", "send", 0)
            .ready
            .is_empty()
    );
    let drained = gate.accept(1, "first", "send", 1);
    assert_eq!(drained.ready.len(), PENDING_LIMIT + 1);
    assert_eq!(gate.last(), 1 + PENDING_LIMIT as u64);

    let mut seen: CommandGate<()> = CommandGate::new();
    for seq in 1..=SEEN_LIMIT as u64 {
        assert_eq!(
            seen.accept(seq, &format!("id{seq}"), "send", ())
                .ready
                .len(),
            1
        );
    }
    assert_eq!(
        seen.accept(SEEN_LIMIT as u64 + 1, "id-new", "send", ())
            .ready
            .len(),
        1
    );
    assert_eq!(
        seen.accept(SEEN_LIMIT as u64 + 2, "id1", "send", ())
            .ready
            .len(),
        1,
        "the oldest client_id falls out of the seen window"
    );
}

#[test]
fn replay_buffer_replays_after_seq_and_is_bounded() {
    let mut buffer = ReplayBuffer::new();
    buffer.push(1, "a".to_string());
    buffer.push(2, "b".to_string());
    buffer.push(3, "c".to_string());
    assert_eq!(buffer.after(1), vec!["b".to_string(), "c".to_string()]);
    assert_eq!(buffer.after(0).len(), 3);
    assert!(buffer.after(3).is_empty());

    let mut many = ReplayBuffer::new();
    for seq in 1..=REPLAY_LIMIT as u64 + 1 {
        many.push(seq, format!("f{seq}"));
    }
    let kept = many.after(0);
    assert_eq!(kept.len(), REPLAY_LIMIT);
    assert_eq!(kept[0], "f2");
    assert_eq!(
        kept[kept.len() - 1],
        format!("f{}", REPLAY_LIMIT as u64 + 1)
    );

    let mut big = ReplayBuffer::new();
    big.push(1, "x".repeat(REPLAY_BYTES));
    big.push(2, "y".repeat(REPLAY_BYTES));
    let after = big.after(0);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0], "y".repeat(REPLAY_BYTES));
}

#[test]
fn phone_approval_checks_read_only_expiry_and_allowances() {
    assert!(phone_approval_allowed(true, true, 100, 50, false, &PhoneApproval::Once).is_ok());
    assert!(phone_approval_allowed(false, true, 100, 50, false, &PhoneApproval::Once).is_err());
    assert!(phone_approval_allowed(true, false, 100, 50, false, &PhoneApproval::Ticket).is_err());
    assert!(
        phone_approval_allowed(
            false,
            false,
            100,
            50,
            false,
            &PhoneApproval::Deny {
                reason: "不".into()
            }
        )
        .is_ok()
    );
    assert!(phone_approval_allowed(true, true, 50, 50, false, &PhoneApproval::Once).is_err());
    assert!(phone_approval_allowed(true, true, 100, 50, true, &PhoneApproval::Once).is_err());
    assert!(
        phone_approval_allowed(
            true,
            true,
            100,
            50,
            true,
            &PhoneApproval::Deny {
                reason: "不".into()
            }
        )
        .is_err()
    );
}

#[test]
fn encrypted_commands_round_trip_for_send_approve_and_stop() {
    let pairing = PairingKey::for_test([6; 32]);
    let (desktop_secret, desktop_public) = e2ee::generate().unwrap();
    let payloads = [
        r#"{"type":"send","text":"你好"}"#,
        r#"{"type":"approve","approval_id":"a1","decision":"allow_once"}"#,
        r#"{"type":"stop"}"#,
    ];
    let expected = [
        PhoneCommand::Send("你好".into()),
        PhoneCommand::Approve {
            approval_id: "a1".into(),
            choice: PhoneApproval::Once,
        },
        PhoneCommand::Stop,
    ];
    for (index, payload) in payloads.iter().enumerate() {
        let seq = index as u64 + 1;
        let envelope = e2ee::seal(
            &pairing,
            &desktop_public,
            Direction::PhoneToDesktop,
            "pair-1",
            seq,
            payload.as_bytes(),
        )
        .unwrap();
        let frame = kiana_json::stringify_native(&json!({
            "t": "cmd",
            "pair_id": "pair-1",
            "seq": seq,
            "client_id": format!("c{seq}"),
            "kind": "send",
            "envelope": envelope.to_value(),
        }));
        let Incoming::Cmd {
            seq: got_seq,
            client_id,
            envelope: got_envelope,
            ..
        } = wire::parse(&frame)
        else {
            panic!("cmd frame was not parsed");
        };
        assert_eq!(got_seq, seq);
        assert_eq!(client_id, format!("c{seq}"));
        assert_eq!(got_envelope.aad_seq, seq);
        let plain = e2ee::open(
            &desktop_secret,
            &desktop_public,
            &pairing,
            Direction::PhoneToDesktop,
            "pair-1",
            seq,
            &got_envelope,
        )
        .unwrap();
        assert_eq!(wire::parse_command(&plain), Some(expected[index].clone()));
    }
}
