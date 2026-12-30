use kiana_json::js_object::stringify;
use kiana_protocol::mesh_sync::{
    MAX_MESH_FRAME_BYTES,
    peer::{E2eeEnvelope, MeshFrame},
    policy::{
        ConfigLayer, DeviceSyncConfig, MemoryLayer, SharingScope, TelemetryPipeline,
        TelemetryPrivacyTier,
    },
    relay::{
        MeshRelayWireError, MeshSessionSummary, MeshWireFrame, decode_mesh_frame, encode_mesh_frame,
    },
    status::{
        CeilingDenialReason, DevicePairingApproval, MeshStatusSnapshot, SessionRevocation,
        SyncStatus, TemporarySession,
    },
    wire_integer::MAX_SAFE,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const ENVELOPE: &str = concat!(
    r#"{"algorithm":"x25519-chacha20poly1305-v1","ephemeral_pub_b64":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","#,
    r#""nonce_b64":"AAAAAAAAAAAAAAAA","ciphertext_b64":"AAAAAAAAAAAAAAAAAAAAAA==","aad_seq":1}"#,
);

fn from_json<T: DeserializeOwned>(wire: &str) -> T {
    serde_json::from_value(
        kiana_json::parse(wire).unwrap_or_else(|_| panic!("mesh fixture must be valid JSON")),
    )
    .unwrap_or_else(|_| panic!("mesh fixture must decode to the expected wire type"))
}

fn check_contract<T: DeserializeOwned + Serialize>(fixture: Value) {
    let decoded: T = from_json(&stringify(&fixture));
    assert_eq!(
        serde_json::to_value(decoded)
            .unwrap_or_else(|_| panic!("decoded mesh value must serialize to JSON")),
        fixture
    );
}

#[test]
fn worker_relay_frames_preserve_wire_names_and_round_trip() {
    let frames = [
        r#"{"type":"device_hello","deviceId":"dev","heartbeatIntervalMs":1000,"expiresAt":9000}"#,
        r#"{"type":"heartbeat"}"#,
        r#"{"type":"heartbeat_ack","at":11}"#,
        concat!(
            r#"{"type":"task_dispatch","taskId":"t","deviceId":"dev","expiresAt":5000,"#,
            r#""ephemeral":false,"capability":"filesystem","requiredCapabilities":["git","build","shell"],"#,
            r#""operation":"read","summary":"fixture","payload":{"2":1,"10":0}}"#,
        ),
        r#"{"type":"task_cancel","taskId":"t"}"#,
        r#"{"type":"task_terminal","taskId":"t","status":"completed","output":"done"}"#,
        r#"{"type":"task_terminal","taskId":"t","status":"failed","errorMessage":"failure"}"#,
        r#"{"type":"task_terminal","taskId":"t","status":"cancelled"}"#,
        r#"{"type":"stream_chunk","taskId":"t","content":"fixture"}"#,
        concat!(
            r#"{"type":"approval-challenge","task_id":"t","approval_device_id":"phone","#,
            r#""action_digest":"digest","nonce":"nonce","issued_at_ms":11,"expires_at_ms":22}"#,
        ),
        concat!(
            r#"{"type":"approval-decision","task_id":"t","approval_device_id":"phone","#,
            r#""action_digest":"digest","nonce":"nonce","approved":true,"signature_ed25519_hex":"sig"}"#,
        ),
        r#"{"type":"control_error","code":"closed","message":"fixture"}"#,
    ];
    for fixture in frames {
        let frame =
            decode_mesh_frame(fixture).expect("worker relay fixture must decode as a wire frame");
        assert_eq!(
            encode_mesh_frame(&frame).expect("decoded relay frame must encode for wire comparison"),
            fixture
        );
    }
    let fixture = format!(r#"{{"type":"encrypted_payload","taskId":"t","envelope":{ENVELOPE}}}"#);
    let frame =
        decode_mesh_frame(&fixture).expect("relay must decode a task with an encrypted payload");
    assert_eq!(
        encode_mesh_frame(&frame).expect("encrypted relay frame must re-encode"),
        fixture
    );

    let MeshWireFrame::E2eeCiphertext { envelope, .. } = frame else {
        panic!("expected an encrypted payload");
    };
    assert_eq!(
        envelope,
        E2eeEnvelope::from_json(ENVELOPE)
            .expect("the standalone encrypted envelope fixture must decode")
    );
    assert_eq!(
        envelope
            .to_json()
            .expect("the encrypted envelope must serialize independently"),
        ENVELOPE
    );
}

#[test]
fn worker_relay_keeps_integer_and_frame_limits() {
    let frame = MeshWireFrame::HeartbeatAck { at: MAX_SAFE + 1 };
    let fixture = format!(r#"{{"type":"heartbeat_ack","at":{}}}"#, MAX_SAFE + 1);
    assert!(matches!(
        encode_mesh_frame(&frame),
        Err(MeshRelayWireError::UnsafeWireInteger(_))
    ));
    assert!(matches!(
        decode_mesh_frame(&fixture),
        Err(MeshRelayWireError::UnsafeWireInteger(_))
    ));
    assert!(matches!(
        decode_mesh_frame(&" ".repeat(MAX_MESH_FRAME_BYTES + 1)),
        Err(MeshRelayWireError::FrameTooLarge)
    ));
    assert!(decode_mesh_frame(r#"{"type":"heartbeat_ack","at":1,"extra":true}"#).is_err());
}

#[test]
fn sdk_peer_frames_keep_the_peer_contract() {
    let frames = [
        r#"{"type":"device-hello","device_id":"dev","protocol_version":1,"supports_e2ee":true}"#,
        r#"{"type":"heartbeat","device_id":"dev","sent_at_ms":11}"#,
        concat!(
            r#"{"type":"task-dispatch","task_id":"t","target_device_id":"dev","prompt":"fixture","#,
            r#""requested_access":{"permissions":["read-workspace","write-workspace","execute","network"],"#,
            r#""workspace_paths":["/workspace"],"write_tools":["write"]}}"#,
        ),
        concat!(
            r#"{"type":"approval-challenge","task_id":"t","approval_device_id":"phone","#,
            r#""action_digest":"digest","nonce":"nonce","issued_at_ms":11,"expires_at_ms":22}"#,
        ),
        concat!(
            r#"{"type":"approval-decision","task_id":"t","approval_device_id":"phone","#,
            r#""action_digest":"digest","nonce":"nonce","approved":false,"signature_ed25519_hex":"sig"}"#,
        ),
        r#"{"type":"stream-chunk","task_id":"t","seq":1,"chunk":{"text":"fixture"}}"#,
        r#"{"type":"task-terminal","task_id":"t","status":"denied","message":"fixture"}"#,
    ];
    for fixture in frames {
        let frame =
            MeshFrame::from_json(fixture).expect("peer fixture must decode as a mesh frame");
        assert_eq!(
            frame
                .to_json()
                .expect("decoded peer frame must serialize for wire comparison"),
            fixture
        );
    }
    let fixture = format!(r#"{{"type":"encrypted-payload","envelope":{ENVELOPE}}}"#);
    let frame =
        MeshFrame::from_json(&fixture).expect("peer must accept an encrypted payload frame");
    assert_eq!(
        frame
            .to_json()
            .expect("encrypted peer frame must serialize with its envelope"),
        fixture
    );
}

#[test]
fn cloud_policy_and_cli_summary_round_trip() {
    let fixture = r#"{"telemetryPrivacyTier":"diagnostics","sharingScope":"account_sync"}"#;
    let policy = DeviceSyncConfig::from_json(fixture)
        .expect("device sync settings must accept account sharing");
    assert_eq!(
        policy
            .to_json()
            .expect("device sync policy must serialize to its wire format"),
        fixture
    );
    assert!(policy.can_sync_setting_key("theme"));
    assert!(!policy.can_sync_setting_key("trust.json"));

    check_contract::<ConfigLayer>(json!("portable_profile"));
    check_contract::<MemoryLayer>(json!("ephemeral_session"));
    check_contract::<SharingScope>(json!("team_shared"));
    check_contract::<TelemetryPrivacyTier>(json!("essential"));
    check_contract::<TelemetryPipeline>(json!("crash_diagnostics"));
    check_contract::<SyncStatus>(json!("resync_required"));
    check_contract::<CeilingDenialReason>(json!({
        "reason": "concurrency_limit_reached",
        "limit": 2,
    }));
    check_contract::<MeshSessionSummary>(json!({
        "authenticated_connections": 2,
        "reconnect_attempts": 1,
        "tasks_completed": 3,
        "tasks_failed": 4,
        "tasks_cancelled": 5,
    }));
}

#[test]
fn desktop_status_preserves_casing_uuid_and_exact_revisions() {
    let fixture = json!({
        "configSync": {
            "sharingScope": "account_sync",
            "offline": false,
            "canPullAccount": true,
            "canPublishAccount": true,
            "account": {
                "revision": "9007199254740992",
                "updatedAtMs": 100,
                "topLevelFields": 3,
            },
            "device": {"topLevelFields": 1},
            "lastMerge": {
                "state": "conflict",
                "currentRevision": "9007199254740992",
                "expectedRevision": 1,
                "incomingRevision": "18446744073709551615",
                "changedFieldCount": 1,
                "rollbackAvailable": true,
            },
        },
        "pairingApproval": "pending",
        "temporarySessions": [{
            "sessionId": "123e4567-e89b-12d3-a456-426614174000",
            "state": "active",
            "remainingMs": "9007199254740992",
            "kickOut": "available",
        }],
        "ephemeral": false,
    });
    let snapshot: MeshStatusSnapshot = from_json(&stringify(&fixture));
    assert_eq!(
        kiana_json::parse(
            &snapshot
                .to_json()
                .expect("mesh status snapshot must serialize")
        )
        .expect("serialized mesh status must parse for comparison"),
        fixture
    );
    let session = TemporarySession {
        id: snapshot.temporary_sessions[0].session_id,
        expires_at_ms: MAX_SAFE + 2,
        may_revoke: true,
        revocation: SessionRevocation::None,
    };
    assert_eq!(
        MeshStatusSnapshot::project(
            (snapshot.config_sync.clone(), false),
            DevicePairingApproval::Pending { expires_at_ms: 2 },
            &[session],
            1,
        ),
        snapshot
    );
}
