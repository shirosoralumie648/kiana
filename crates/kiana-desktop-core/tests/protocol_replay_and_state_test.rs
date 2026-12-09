use std::{fs, path::Path};

use kiana_desktop_core::*;
use kiana_session_core::work_protocol::{
    envelope::EventEnvelope,
    errors::{ErrorCode, MessageArg, ProtocolError, UiState},
    foreground::ReplayEffect,
    hello::OFFLINE_AFTER_MS,
};
use serde_json::json;
use sha2::{Digest, Sha256};

#[test]
fn replay_every_fixture() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol/fixtures/replay");
    for entry in fs::read_dir(fixtures).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        let mut engine = ForegroundStateEngine::default();
        if name == "contract_mismatch" {
            engine.expect_contract("w_01".into(), "expected_contract".into());
        }
        let bytes = fs::read(&path).unwrap();
        let mut statuses = vec![];
        let mut errors = vec![];
        for (index, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
            if let Err(error) = engine.receive_line(line, index as u64) {
                errors.push(error);
            }
            statuses.push(engine.status());
        }
        match name {
            "normal" | "out_of_order" | "heartbeat" | "dynamic" | "contract_mismatch"
            | "duplicate" | "regression" => {
                assert!(errors.is_empty(), "{name}: {errors:?}");
                assert_eq!(engine.status(), SyncStatus::Current, "{name}");
                assert_eq!(engine.last_seq(), Some(5), "{name}");
            }
            "unknown" => {
                assert!(errors.is_empty(), "{name}: {errors:?}");
                assert_eq!(engine.status(), SyncStatus::Current, "{name}");
                assert_eq!(engine.replay().unknown_event_count, 2);
                assert_eq!(engine.replay().unknown_field_count, 3);
                assert!(engine.is_read_only("w_01"));
            }
            "gap" => {
                assert_eq!(errors, [ErrorCode::ResyncRequired]);
                assert_eq!(statuses[1..3], [SyncStatus::ResyncRequired; 2]);
                assert_eq!(engine.status(), SyncStatus::Current);
            }
            "line_too_long" => {
                assert_eq!(errors, [ErrorCode::LineTooLong]);
                assert_eq!(statuses[1..], [SyncStatus::ResyncRequired; 2]);
                assert_eq!(engine.last_seq(), Some(0));
            }
            "truncated" => {
                assert_eq!(errors, [ErrorCode::InvalidParams]);
                assert_eq!(engine.status(), SyncStatus::ResyncRequired);
            }
            "overflow_events" | "overflow_bytes" | "overflow_notice" => {
                assert_eq!(errors, [ErrorCode::ResyncRequired], "{name}");
                assert_eq!(engine.status(), SyncStatus::ResyncRequired, "{name}");
                assert!(engine.is_read_only("w_01"));
                // 断连后状态必须转为 Offline，不能卡在 ResyncRequired。
                engine.disconnected();
                assert_eq!(engine.status(), SyncStatus::Offline);
                engine.reconnected(1000);
                assert_eq!(engine.status(), SyncStatus::AwaitingSnapshot);
            }
            _ => panic!("Unclassified replay fixture: {name}"),
        }
    }
}

#[test]
fn projection_preserves_snapshot_on_gap_and_tracks_unknown_events() {
    let snapshot = json!({
        "schema_version": 3, "session_id": "session", "watermark_seq": 7,
        "focus": {"resolution": "none"}, "candidates": [],
        "inbox_counts": {"unread": 0, "receipt": 0, "failure": 0, "approval": 0, "needs_user": 0},
        "work_views": [], "incomplete": false
    });
    let mut engine = ForegroundStateEngine::default();
    let snapshot: ForegroundSnapshot = serde_json::from_value(snapshot).unwrap();
    engine.install_snapshot(snapshot.clone()).unwrap();
    let unknown_delta = serde_json::from_value(json!({
        "from_seq": 7, "to_seq": 8,
        "events": [{"seq": 8, "work_uid": "", "type": "unknown_required", "payload": {}}]
    }))
    .unwrap();
    assert!(engine.apply_delta(unknown_delta).is_ok());
    assert_eq!(engine.replay().unknown_event_count, 1);

    let gap_delta = serde_json::from_value(json!({
        "from_seq": 10, "to_seq": 11,
        "events": [{"seq": 11, "work_uid": "", "type": "inbox_added", "payload": {}}]
    }))
    .unwrap();
    assert_eq!(
        engine.apply_delta(gap_delta),
        Err(ErrorCode::ResyncRequired)
    );
    assert!(engine.is_read_only(""));
    let mut refreshed = snapshot;
    refreshed.watermark_seq = 12;
    engine.install_snapshot(refreshed).unwrap();
    assert_eq!(engine.status(), SyncStatus::Current);
}

#[test]
fn resync_gate_preserves_the_replay_until_a_new_snapshot() {
    let mut normal =
        include_str!("../../../protocol/fixtures/replay/normal.jsonl").split_inclusive('\n');
    let initial = normal.next().unwrap().as_bytes();
    let delta = normal.next().unwrap().as_bytes();
    let future_event = include_str!("../../../protocol/fixtures/replay/unknown.jsonl")
        .split_inclusive('\n')
        .nth(1)
        .unwrap();
    let mut liveness = include_str!("../../../protocol/fixtures/replay/heartbeat.jsonl")
        .split_inclusive('\n')
        .skip(1);
    let connected = liveness.next().unwrap();
    let heartbeat = liveness.next().unwrap();
    let refreshed = include_str!("../../../protocol/fixtures/replay/gap.jsonl")
        .split_inclusive('\n')
        .nth(3)
        .unwrap();

    let mut engine = ForegroundStateEngine::default();
    assert_eq!(engine.receive_line(initial, 0), Ok(ReplayEffect::Applied));
    let snapshot = engine.snapshot().unwrap().clone();
    let unknown_fields = engine.replay().unknown_field_count;
    assert_eq!(engine.receive_line(b"{", 1), Err(ErrorCode::InvalidParams));
    assert_eq!(engine.receive_line(delta, 2), Ok(ReplayEffect::Ignored));
    assert_eq!(
        engine.receive_line(future_event.as_bytes(), 3),
        Ok(ReplayEffect::Ignored)
    );
    let event: EventEnvelope = serde_json::from_slice(delta).unwrap();
    assert_eq!(engine.receive(event, 4), Ok(ReplayEffect::Ignored));
    assert_eq!(engine.snapshot(), Some(&snapshot));
    assert_eq!(engine.replay().unknown_field_count, unknown_fields);
    assert_eq!(engine.replay().unknown_event_count, 0);
    assert_eq!(engine.replay().lane_seq(""), None);
    assert_eq!(engine.status(), SyncStatus::ResyncRequired);

    let event = serde_json::from_str(connected).unwrap();
    assert_eq!(engine.receive(event, 10), Ok(ReplayEffect::Heartbeat));
    assert_eq!(
        engine.receive_line(heartbeat.as_bytes(), 20),
        Ok(ReplayEffect::Heartbeat)
    );
    assert!(engine.check_liveness(OFFLINE_AFTER_MS + 19));
    assert_eq!(engine.status(), SyncStatus::ResyncRequired);
    assert_eq!(
        engine.receive_line(refreshed.as_bytes(), OFFLINE_AFTER_MS + 19),
        Ok(ReplayEffect::Applied)
    );
    assert_eq!(engine.last_seq(), Some(5));
    assert_eq!(engine.status(), SyncStatus::Current);
}

#[test]
fn operation_whitelist_and_ui_error_mapping() {
    let map = OperationMap::embedded();
    for method in [
        "focus.use",
        "focus.renew",
        "inbox.read",
        "approval.decide_batch",
        "work.command",
        "config.get",
        "config.set",
    ] {
        assert_eq!(map.validate(method), Ok(()), "{method}");
    }
    for method in [
        "attention.timeout",
        "portfolio.list",
        "approve",
        "context_expand",
        "focus_use",
        "hello",
        "shutdown",
    ] {
        assert_eq!(
            map.validate(method),
            Err(ErrorCode::CapabilityDenied),
            "{method}"
        );
    }
    for method in [
        "work.verify",
        "work.accept",
        "work.reject",
        "extension_ui_response",
    ] {
        assert_eq!(map.validate(method), Err(ErrorCode::DeprecatedMethod));
    }
    let loaded = OperationMap::from_json(
        r#"[
        {"operation_id":"label","wire_command":"detail.read","v1_status":"in"},
        {"operation_id":"focus.use","wire_command":"focus.use","v1_status":"in"}
    ]"#,
    )
    .unwrap();
    assert!(loaded.validate("detail.read").is_ok());
    assert!(loaded.validate("focus.use").is_err());

    let mut error = ProtocolError::with_data(ErrorCode::SeqGap, json!({"retry_after_ms": 300}));
    error
        .message_args
        .push(MessageArg::Text("sk-SECRET-DO-NOT-LEAK".into()));
    let mapped = protocol_ui_error(&error, "trace");
    assert_eq!(mapped.state, UiState::Offline);
    assert_eq!(mapped.reason, "E_SEQ_GAP");
    assert_eq!(mapped.trace_id, "trace");
    assert_eq!(mapped.retry_after_ms, Some(300));
    assert_eq!(
        mapped.suggested_action.unwrap().command,
        "foreground.snapshot"
    );
    assert_eq!(mapped.message_args, [MessageArg::Text("[redacted]".into())]);
    // 词边界保护：普通连字符标识符不被误杀，secret=/api-key= 必须脱敏。
    assert_eq!(
        redact("task-runner disk-usage secret=TOPSECRET api-key=KEY", &[]),
        "task-runner disk-usage [redacted] [redacted]"
    );
    let wire = serde_json::to_value(protocol_ui_error(
        &ProtocolError::new(ErrorCode::SeqGap),
        "trace",
    ))
    .unwrap();
    assert_eq!(wire.as_object().unwrap().len(), 8);
    assert_eq!(wire["state"], "offline");
}

#[test]
fn desktop_preferences_migrate_and_persist_only_whitelisted_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.json");
    assert_eq!(
        DesktopStateV1::load(&path).unwrap(),
        DesktopStateV1::default()
    );
    fs::write(
        &path,
        r#"{
        "version":0, "recent_works":["w_1"], "last_focus_work_uid":"w_1",
        "window_bounds":{"x":-10,"y":30,"width":1200,"height":768},
        "message":"private text","args":{"key":"private text"},"evidence":"private text"
    }"#,
    )
    .unwrap();
    let state = DesktopStateV1::load(&path).unwrap();
    assert_eq!(state.version, 1);
    assert_eq!(state.recent_works, ["w_1"]);
    assert_eq!(state.last_focus_work_uid.as_deref(), Some("w_1"));
    assert_eq!(state.window_bounds.unwrap().x, -10);
    state.save(&path).unwrap();
    assert_eq!(DesktopStateV1::load(&path).unwrap(), state);
    let stored = fs::read_to_string(&path).unwrap();
    assert!(!stored.contains("private text"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&stored)
            .unwrap()
            .as_object()
            .unwrap()
            .len(),
        6
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    fs::write(&path, r#"{"version":2}"#).unwrap();
    assert!(matches!(
        DesktopStateV1::load(&path),
        Err(DesktopStateError::UnsupportedVersion)
    ));
    assert!(matches!(
        state.save(&path),
        Err(DesktopStateError::UnsupportedVersion)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"version":2}"#);
}

#[test]
fn deep_links_allow_only_the_projection_route_and_query() {
    let uri = "kiana://w/w_1/r/r_1?n=n_1&a=&v=v3&as_of=17";
    for resolution in [
        LinkResolution::Valid,
        LinkResolution::Superseded,
        LinkResolution::Expired,
        LinkResolution::Forbidden,
        LinkResolution::NotFound,
    ] {
        let (result, target) = resolve_link(uri, |target| {
            assert_eq!(target.notification_id.as_deref(), Some("n_1"));
            assert_eq!(target.as_of_seq, Some(17));
            resolution
        });
        assert_eq!(result, resolution);
        assert_eq!(target.is_some(), resolution == LinkResolution::Valid);
    }
    for bad in [
        "https://w/w/r/r",
        "kiana://run/w/r/r",
        "kiana://w//r/r",
        "kiana://w/w/r/",
        "kiana://w/w/r/r?token=value",
        "kiana://w@evil/w/r/r",
        "kiana://w/../r/r",
        "kiana://w/w/r/r/extra",
        "kiana://w/w/r/r?command=run",
        "kiana://w/w/r/r?n=a&n=b",
        "kiana://w/w/r/r?as_of=9007199254740992",
        "kiana://w/w/r/r?as_of=-1",
        "kiana://w/w/r/r?as_of=1e3",
        "kiana://w/w/r/r?n=a&&v=b",
        "kiana://w/w/r/r#fragment",
        "kiana://w/w/r/r?n=%61",
    ] {
        assert_eq!(
            resolve_link(bad, |_| panic!("Invalid link reached lookup")),
            (LinkResolution::NotFound, None)
        );
    }
}

struct Verifier(Vec<u8>);

impl SignatureVerifier for Verifier {
    fn verify(&self, manifest: &[u8], signature: &str) -> bool {
        manifest == self.0 && signature == "fixture-signature"
    }
}

fn update() -> (UpdatePolicy, UpdateManifest, Vec<u8>) {
    let artifact = b"replacement binary".to_vec();
    let manifest = UpdateManifest {
        version: "2.0.0".into(),
        source: "https://releases.example.test/desktop".into(),
        sha256: hex::encode(Sha256::digest(&artifact)),
        signature: "fixture-signature".into(),
        kill_switch: false,
        target_triple: "x86_64-unknown-linux-gnu".into(),
        component: "kiana-host".into(),
        key_id: "fixture-key".into(),
    };
    (
        UpdatePolicy {
            https_hosts: vec!["releases.example.test".into()],
            target_triple: manifest.target_triple.clone(),
            component: manifest.component.clone(),
            ..Default::default()
        },
        manifest,
        artifact,
    )
}

#[test]
fn oversized_frame_reports_its_limit_without_inviting_resync() {
    let error = ProtocolError::with_data(ErrorCode::LineTooLong, json!({"retry_after_ms": 300}));
    let mapped = protocol_ui_error(&error, "trace");
    assert_eq!(mapped.state, UiState::Error);
    assert_eq!(mapped.reason, "E_LINE_TOO_LONG");
    assert_eq!(mapped.message_key, "error_code.e_line_too_long");
    assert!(matches!(
        mapped.message_args.as_slice(),
        [MessageArg::Text(cause)] if cause.contains("8 MiB limit")
    ));
    assert_eq!(mapped.retry_after_ms, None);
    assert_eq!(mapped.suggested_action, None);
}

#[test]
fn updates_verify_policy_digest_and_signature_before_staging() {
    let (mut policy, mut manifest, artifact) = update();
    let verifier = Verifier(manifest.signing_bytes());
    for current in ["2.1.0", "10.0.0"] {
        assert!(matches!(
            policy.stage(current, manifest.clone(), artifact.clone(), &verifier),
            Err(UpdateError::Downgrade)
        ));
    }
    for current in ["2.0", "02.0.0", "2.0.0-beta.01", "2.0.0+bad+build"] {
        assert!(matches!(
            policy.stage(current, manifest.clone(), artifact.clone(), &verifier),
            Err(UpdateError::InvalidVersion)
        ));
    }
    assert_eq!(
        policy
            .stage("2.0.0-rc.1", manifest.clone(), artifact.clone(), &verifier)
            .unwrap()
            .status(),
        UpdateStageStatus::ReadyToInstall
    );
    assert!(matches!(
        policy.stage("1.0.0", manifest.clone(), b"tampered".to_vec(), &verifier),
        Err(UpdateError::Digest)
    ));

    for source in [
        "http://releases.example.test/desktop",
        "https://releases.example.test.evil/desktop",
        "https://releases.example.test@evil/desktop",
        "https://evil/desktop",
        "file://evil/desktop",
        "https://releases.example.test\\@evil/desktop",
    ] {
        assert!(policy.validate_source(source).is_err(), "{source}");
    }
    manifest.signature = "bad-signature".into();
    assert!(matches!(
        policy.stage("2.0.0", manifest.clone(), artifact.clone(), &verifier),
        Err(UpdateError::Signature)
    ));
    manifest.signature = "fixture-signature".into();
    manifest.version = "3.0.0".into();
    assert!(matches!(
        policy.stage("1.0.0", manifest.clone(), artifact.clone(), &verifier),
        Err(UpdateError::Signature)
    ));
    manifest.kill_switch = true;
    assert!(matches!(
        policy.stage("1.0.0", manifest.clone(), artifact.clone(), &verifier),
        Err(UpdateError::Disabled)
    ));
    manifest.kill_switch = false;
    policy.kill_switch = true;
    assert!(matches!(
        policy.stage("1.0.0", manifest, artifact, &verifier),
        Err(UpdateError::Disabled)
    ));
}

#[test]
fn verified_update_replaces_and_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("host");
    let backup = dir.path().join("host.update-backup");
    fs::write(&target, b"original binary").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let (mut policy, manifest, artifact) = update();
    policy.local_root = Some(dir.path().into());
    #[cfg(unix)]
    assert!(
        policy
            .validate_source(&format!("file://{}", target.display()))
            .is_ok()
    );
    let verifier = Verifier(manifest.signing_bytes());
    let stage = || {
        policy
            .stage("1.0.0", manifest.clone(), artifact.clone(), &verifier)
            .unwrap()
    };

    assert!(matches!(
        stage().install(&target, |installed| {
            assert_eq!(fs::read(&backup).unwrap(), b"original binary");
            assert_eq!(fs::read(installed).unwrap(), artifact);
            false
        }),
        Err(UpdateError::HealthCheck)
    ));
    assert_eq!(fs::read(&target).unwrap(), b"original binary");
    assert!(!backup.exists());
    stage()
        .install(&target, |installed| {
            fs::read(installed).unwrap() == artifact
        })
        .unwrap();
    assert_eq!(fs::read(&target).unwrap(), artifact);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    fs::write(&backup, b"original binary").unwrap();
    fs::write(&target, b"interrupted installation").unwrap();
    assert!(matches!(
        stage().install(&target, |_| true),
        Err(UpdateError::PendingBackup)
    ));
    assert!(StagedUpdate::recover_interrupted(&target).unwrap());
    assert_eq!(fs::read(&target).unwrap(), b"original binary");
    assert!(!StagedUpdate::recover_interrupted(&target).unwrap());
}

#[test]
fn diagnostics_strip_controls_and_redact_credentials() {
    let input = concat!(
        "visible \x1b[31msk-SECRET-DO-NOT-LEAK\x1b[0m ",
        "ghp_AAAA gho_BBBB ghu_CCCC ghs_DDDD ghr_EEEE github_pat_FFFF ",
        "AKIA1234567890ABCDEF Bearer\tBEARER-VALUE ",
        "password = 'WITH SPACE' passwd:PASSWD api_key/KEY-VALUE access_token=ACCESS ",
        "\"client_secret\":\"CLIENT\\\"SECRET\" token=TOKEN custom_secret ",
        "-----BEGIN RSA PRIVATE KEY-----\nPRIVATE-KEY\n-----END RSA PRIVATE KEY----- ",
        "cookie = session=COOKIE;",
    );
    let redacted = redact(input, &["custom_secret"]);
    for secret in [
        "sk-SECRET-DO-NOT-LEAK",
        "ghp_AAAA",
        "gho_BBBB",
        "ghu_CCCC",
        "ghs_DDDD",
        "ghr_EEEE",
        "github_pat_FFFF",
        "AKIA1234567890ABCDEF",
        "BEARER-VALUE",
        "WITH SPACE",
        "PASSWD",
        "KEY-VALUE",
        "ACCESS",
        "CLIENT",
        "TOKEN",
        "custom_secret",
        "PRIVATE-KEY",
        "COOKIE",
    ] {
        assert!(!redacted.contains(secret), "Leaked {secret}: {redacted}");
    }
    assert!(redacted.starts_with("visible"));
    assert!(redacted.chars().all(|ch| !ch.is_control()));
    assert_eq!(redact("sk-ABCD \x1b]0;hidden\x07ok", &[]), "[redacted] ok");
}
