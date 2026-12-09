use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kiana_server::mesh_client::{
    MeshAdmission, MeshBridgeAction, MeshCapability, MeshLocalCeiling, MeshOperation,
    MeshReconnectPolicy, MeshRelayBridge, MeshRelayEndpoint, MeshRelayState, MeshTaskDispatch,
    MeshWireFrame, decode_mesh_frame, encode_mesh_frame,
};
use kiana_server::rpc_types::RpcCommand;
use kiana_session_core::work_protocol::{TRANSPORT_VERSION, commands::SessionPrompt};
use serde_json::{Map, Value, json};
use uuid::Uuid;

struct TempWorkspace(PathBuf);

impl TempWorkspace {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kiana-mesh-test-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("workspace")).unwrap();
        fs::write(path.join("workspace/notes.txt"), "test content").unwrap();
        Self(path)
    }

    fn root(&self) -> PathBuf {
        self.0.join("workspace")
    }

    fn read_task(&self) -> MeshTaskDispatch {
        task_with_path(&self.root().join("notes.txt"))
    }

    fn write_task(&self) -> MeshTaskDispatch {
        let mut task = self.read_task();
        task.operation = MeshOperation::Write;
        task.payload
            .as_mut()
            .unwrap()
            .insert("commandSummary".into(), "Update the test notes".into());
        task
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn task_with_path(path: &Path) -> MeshTaskDispatch {
    MeshTaskDispatch {
        task_id: "task-test".into(),
        device_id: "node-a".into(),
        expires_at: 5_000,
        ephemeral: false,
        capability: MeshCapability::Filesystem,
        required_capabilities: vec![MeshCapability::Filesystem],
        operation: MeshOperation::Read,
        summary: "Read the test notes".into(),
        payload: Some(Map::from_iter([(
            "path".into(),
            Value::String(path.to_str().unwrap().into()),
        )])),
        envelope: None,
    }
}

const WORKER_HELLO: &str =
    r#"{"type":"device_hello","deviceId":"node-a","heartbeatIntervalMs":20000,"expiresAt":9000}"#;
const WORKER_ENCRYPTED_DISPATCH: &str = concat!(
    r#"{"type":"task_dispatch","taskId":"encrypted-test","deviceId":"node-a","expiresAt":5000,"#,
    r#""ephemeral":false,"capability":"filesystem","requiredCapabilities":["filesystem"],"#,
    r#""operation":"write","summary":"Update the test notes","envelope":{"#,
    r#""algorithm":"x25519-chacha20poly1305-v1","aad_seq":1,"#,
    r#""ephemeral_pub_b64":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","#,
    r#""nonce_b64":"AAAAAAAAAAAAAAAA","ciphertext_b64":"AAAAAAAAAAAAAAAAAAAAAA=="}}"#
);

fn connect_bridge(ceiling: MeshLocalCeiling) -> MeshRelayBridge {
    let mut bridge = MeshRelayBridge::new("node-a", ceiling, false);
    assert_eq!(bridge.state(), MeshRelayState::Disconnected);
    bridge.begin_connecting().unwrap();
    assert_eq!(bridge.state(), MeshRelayState::Connecting);
    let hello = decode_mesh_frame(WORKER_HELLO).unwrap();
    assert!(matches!(
        bridge.handle_inbound(hello, 100).unwrap(),
        MeshBridgeAction::None
    ));
    assert_eq!(bridge.state(), MeshRelayState::Authenticated);
    bridge
}

#[test]
fn relay_endpoint_requires_tls_except_for_exact_test_loopbacks() {
    for secure in [
        "wss://relay.example/api/v1/mesh/connect",
        "wss://relay.example:8443/api/v1/mesh/connect",
    ] {
        assert_eq!(
            MeshRelayEndpoint::parse(secure, false).unwrap().as_str(),
            secure
        );
    }

    for loopback in [
        "ws://127.0.0.1:12345/connect",
        "ws://localhost:12345/connect",
        "ws://[::1]:12345/connect",
    ] {
        assert!(
            MeshRelayEndpoint::parse(loopback, true).is_ok(),
            "{loopback}"
        );
        assert!(
            MeshRelayEndpoint::parse(loopback, false).is_err(),
            "{loopback}"
        );
    }

    for rejected in [
        "https://relay.example/api/v1/mesh/connect",
        "ws://relay.example/connect",
        "ws://localhost.example/connect",
        "ws://127.0.0.2/connect",
        "ws://[::ffff:127.0.0.1]/connect",
        "ws://localhost@relay.example/connect",
        "wss://user:secret@relay.example/connect",
        "wss://@relay.example/connect",
        "wss:///connect",
    ] {
        assert!(
            MeshRelayEndpoint::parse(rejected, true).is_err(),
            "{rejected}"
        );
    }
}

#[test]
fn ceiling_defaults_to_read_only_and_blocks_outside_workspace_paths() {
    let workspace = TempWorkspace::new();
    let default = MeshLocalCeiling::default();
    assert!(!default.allow_write && !default.allow_execute && !default.allow_network);
    assert!(
        default
            .validate_task_request(&workspace.read_task())
            .is_err()
    );

    let ceiling = MeshLocalCeiling {
        allowed_workspace_roots: vec![workspace.root()],
        ..default
    };
    assert_eq!(
        ceiling
            .validate_task_request(&workspace.read_task())
            .unwrap(),
        MeshAdmission::Allowed
    );
    assert!(
        ceiling
            .validate_task_request(&workspace.write_task())
            .is_err()
    );

    let sibling = workspace.0.join("workspace-sibling");
    fs::create_dir(&sibling).unwrap();
    let path = sibling.join("notes.txt");
    fs::write(&path, "outside test notes").unwrap();
    for path in [path, workspace.root().join("../workspace/notes.txt")] {
        assert!(
            ceiling
                .validate_task_request(&task_with_path(&path))
                .is_err(),
            "{path:?}"
        );
    }
    assert_eq!(
        ceiling
            .validate_task_request(&task_with_path(Path::new("notes.txt")))
            .unwrap(),
        MeshAdmission::Allowed
    );
    let multiple_roots = MeshLocalCeiling {
        allowed_workspace_roots: vec![workspace.root(), sibling],
        ..ceiling.clone()
    };
    assert!(
        multiple_roots
            .validate_task_request(&task_with_path(Path::new("notes.txt")))
            .is_err()
    );

    let mut shell_task = workspace.write_task();
    shell_task.required_capabilities.push(MeshCapability::Shell);
    let write_only = MeshLocalCeiling {
        allow_write: true,
        ..ceiling
    };
    assert!(write_only.validate_task_request(&shell_task).is_err());
}

#[cfg(unix)]
#[test]
fn ceiling_rechecks_symlink_destinations_against_canonical_workspace() {
    let workspace = TempWorkspace::new();
    let outside = workspace.0.join("outside-notes.txt");
    let escape = workspace.root().join("outside-link.txt");
    fs::write(&outside, "outside test notes").unwrap();
    std::os::unix::fs::symlink(outside, &escape).unwrap();
    let ceiling = MeshLocalCeiling {
        allowed_workspace_roots: vec![workspace.root()],
        ..MeshLocalCeiling::default()
    };
    assert!(
        ceiling
            .validate_task_request(&task_with_path(&escape))
            .is_err()
    );
}

#[test]
fn worker_frames_round_trip_with_javascript_json_bytes() {
    let hello = decode_mesh_frame(WORKER_HELLO).unwrap();
    assert_eq!(encode_mesh_frame(&hello).unwrap(), WORKER_HELLO);
    let heartbeat = r#"{"type":"heartbeat"}"#;
    assert_eq!(
        encode_mesh_frame(&decode_mesh_frame(heartbeat).unwrap()).unwrap(),
        heartbeat
    );

    let dispatch = concat!(
        r#"{"type":"task_dispatch","taskId":"task-test","deviceId":"node-a","expiresAt":5000,"#,
        r#""ephemeral":false,"capability":"filesystem","requiredCapabilities":["filesystem"],"#,
        r#""operation":"write","summary":"测试","payload":{"10":-0.0,"2":1.0}}"#
    );
    let frame = decode_mesh_frame(dispatch).unwrap();
    assert!(matches!(frame, MeshWireFrame::TaskDispatch(_)));
    let bytes = encode_mesh_frame(&frame).unwrap();
    assert!(bytes.contains(r#""payload":{"2":1,"10":0}"#), "{bytes}");
    assert_eq!(
        encode_mesh_frame(&decode_mesh_frame(&bytes).unwrap()).unwrap(),
        bytes
    );

    for wire in [
        r#"{"type":"heartbeat_ack","at":121}"#,
        r#"{"type":"task_cancel","taskId":"task-test"}"#,
        r#"{"type":"task_terminal","taskId":"task-test","status":"completed"}"#,
        r#"{"type":"stream_chunk","taskId":"task-test","content":"测试"}"#,
        r#"{"type":"control_error","code":"test_error","message":"test fixture"}"#,
        concat!(
            r#"{"type":"approval-challenge","task_id":"task-test","approval_device_id":"phone-a","#,
            r#""action_digest":"digest-fixture","nonce":"test-nonce","issued_at_ms":110,"expires_at_ms":200}"#
        ),
        concat!(
            r#"{"type":"approval-decision","task_id":"task-test","approval_device_id":"phone-a","#,
            r#""action_digest":"digest-fixture","nonce":"test-nonce","approved":false,"signature_ed25519_hex":"test-signature"}"#
        ),
        concat!(
            r#"{"type":"encrypted_payload","taskId":"task-test","envelope":{"#,
            r#""algorithm":"x25519-chacha20poly1305-v1","ephemeral_pub_b64":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","#,
            r#""nonce_b64":"AAAAAAAAAAAAAAAA","ciphertext_b64":"AAAAAAAAAAAAAAAAAAAAAA==","aad_seq":1}}"#
        ),
    ] {
        let frame = decode_mesh_frame(wire).unwrap();
        assert_eq!(
            decode_mesh_frame(&encode_mesh_frame(&frame).unwrap()).unwrap(),
            frame
        );
    }

    assert!(decode_mesh_frame(r#"{"type":"unknown_mesh_frame"}"#).is_err());
    assert!(decode_mesh_frame(&WORKER_HELLO.replace("9000", "9007199254740992")).is_err());
}

#[test]
fn dispatch_requires_an_authenticated_connection_for_the_bound_device() {
    let workspace = TempWorkspace::new();
    let ceiling = MeshLocalCeiling {
        allowed_workspace_roots: vec![workspace.root()],
        ..MeshLocalCeiling::default()
    };
    let task = MeshWireFrame::TaskDispatch(workspace.read_task());
    let mut bridge = MeshRelayBridge::new("node-a", ceiling, false);
    assert!(bridge.handle_inbound(task.clone(), 100).is_err());
    bridge.begin_connecting().unwrap();
    assert!(bridge.handle_inbound(task.clone(), 105).is_err());
    let wrong_device = decode_mesh_frame(&WORKER_HELLO.replace("node-a", "node-b")).unwrap();
    assert!(bridge.handle_inbound(wrong_device, 110).is_err());
    assert_eq!(bridge.state(), MeshRelayState::Connecting);
    bridge
        .handle_inbound(decode_mesh_frame(WORKER_HELLO).unwrap(), 115)
        .unwrap();
    let mut misdirected = workspace.read_task();
    misdirected.device_id = "node-b".into();
    assert!(
        bridge
            .handle_inbound(MeshWireFrame::TaskDispatch(misdirected), 119)
            .is_err()
    );
    assert!(matches!(
        bridge.handle_inbound(task.clone(), 120).unwrap(),
        MeshBridgeAction::Dispatch(_)
    ));
    bridge.begin_draining().unwrap();
    assert_eq!(bridge.state(), MeshRelayState::Draining);
    assert!(bridge.handle_inbound(task, 125).is_err());
    bridge.disconnect();
    assert_eq!(bridge.state(), MeshRelayState::Disconnected);
}

#[test]
fn required_e2ee_rejects_plaintext_and_checks_authenticated_payload() {
    let workspace = TempWorkspace::new();
    let ceiling = MeshLocalCeiling {
        allow_write: true,
        require_e2ee: true,
        require_step_up_for_writes: false,
        allowed_workspace_roots: vec![workspace.root()],
        ..MeshLocalCeiling::default()
    };
    let plaintext = workspace.write_task();
    assert!(ceiling.validate_task_request(&plaintext).is_err());
    let mut bridge = connect_bridge(ceiling);
    assert!(
        bridge
            .handle_inbound(MeshWireFrame::TaskDispatch(plaintext.clone()), 110)
            .is_err()
    );

    let frame = decode_mesh_frame(WORKER_ENCRYPTED_DISPATCH).unwrap();
    let MeshBridgeAction::EncryptedTask(encrypted) = bridge.handle_inbound(frame, 120).unwrap()
    else {
        panic!("ciphertext must wait for authentication before dispatch");
    };
    let payload = plaintext.payload.unwrap();
    let action = bridge.accept_encrypted_task(encrypted, 130, |task, envelope| {
        assert_eq!(task.task_id, "encrypted-test");
        assert_eq!(envelope.aad_seq, 1);
        Ok(payload)
    });
    let MeshBridgeAction::Dispatch(request) = action.unwrap() else {
        panic!("authenticated and locally allowed payload must dispatch");
    };
    assert_eq!(request.workspace_path, workspace.root().join("notes.txt"));

    let later_ciphertext = WORKER_ENCRYPTED_DISPATCH
        .replace("encrypted-test", "encrypted-outside-root")
        .replace("\"aad_seq\":1", "\"aad_seq\":2");
    let MeshBridgeAction::EncryptedTask(encrypted) = bridge
        .handle_inbound(decode_mesh_frame(&later_ciphertext).unwrap(), 135)
        .unwrap()
    else {
        panic!("ciphertext must still wait for authentication");
    };
    let outside = workspace.0.join("outside-notes.txt");
    fs::write(&outside, "outside test notes").unwrap();
    let mut outside_payload = workspace.write_task().payload.unwrap();
    outside_payload.insert("path".into(), outside.to_str().unwrap().into());
    assert!(
        bridge
            .accept_encrypted_task(encrypted, 140, |_, _| Ok(outside_payload))
            .is_err()
    );
}

#[test]
fn cancelled_encrypted_dispatch_cannot_reach_the_host_opener() {
    let workspace = TempWorkspace::new();
    let ceiling = MeshLocalCeiling {
        allow_write: true,
        allowed_workspace_roots: vec![workspace.root()],
        ..MeshLocalCeiling::default()
    };
    let mut bridge = connect_bridge(ceiling);
    let frame = decode_mesh_frame(WORKER_ENCRYPTED_DISPATCH).unwrap();
    let MeshBridgeAction::EncryptedTask(task) = bridge.handle_inbound(frame, 110).unwrap() else {
        panic!("ciphertext must wait for authentication");
    };
    let cancel = decode_mesh_frame(r#"{"type":"task_cancel","taskId":"encrypted-test"}"#).unwrap();
    assert_eq!(
        bridge.handle_inbound(cancel, 115).unwrap(),
        MeshBridgeAction::Cancel(task.task_id.clone())
    );
    assert!(
        bridge
            .accept_encrypted_task(task, 120, |_, _| panic!("cancelled task reached opener"))
            .is_err()
    );
}

#[test]
fn step_up_uses_trusted_one_time_approval_and_adapts_to_rpc_prompt() {
    let workspace = TempWorkspace::new();
    let ceiling = MeshLocalCeiling {
        allow_write: true,
        allowed_workspace_roots: vec![workspace.root()],
        ..MeshLocalCeiling::default()
    };
    let task = workspace.write_task();
    assert_eq!(
        ceiling.validate_task_request(&task).unwrap(),
        MeshAdmission::StepUpRequired
    );
    let mut bridge = connect_bridge(ceiling);
    let MeshBridgeAction::StepUp(challenge) = bridge
        .handle_inbound(MeshWireFrame::TaskDispatch(task.clone()), 110)
        .unwrap()
    else {
        panic!("write must wait for local Step-up Approval");
    };
    assert_eq!(challenge.task_id, task.task_id);
    assert!(
        bridge
            .decide_step_up(&challenge.task_id, "wrong-nonce", true, 115)
            .is_err()
    );

    let untrusted_decision = decode_mesh_frame(&kiana_json::js_object::stringify(&json!({
        "type": "approval-decision",
        "task_id": challenge.task_id,
        "approval_device_id": "mobile-a",
        "action_digest": "digest-fixture",
        "nonce": challenge.nonce,
        "approved": true,
        "signature_ed25519_hex": "ab".repeat(64),
    })))
    .unwrap();
    let result = bridge.handle_inbound(untrusted_decision, 120);
    assert!(!matches!(result, Ok(MeshBridgeAction::Dispatch(_))));

    let MeshBridgeAction::Dispatch(request) = bridge
        .decide_step_up(&challenge.task_id, &challenge.nonce, true, 125)
        .unwrap()
    else {
        panic!("trusted approval must release the pending request");
    };
    assert_eq!(request.workspace_path, workspace.root().join("notes.txt"));
    assert!(matches!(
        request.command,
        RpcCommand::Prompt { ref id, ref message, .. }
            if id.as_deref() == Some(task.task_id.as_str()) && message.contains("Update the test notes")
    ));
    let v3 = request.to_v3_request("local-session".into(), 42).unwrap();
    assert_eq!(v3.v, TRANSPORT_VERSION);
    assert_eq!(v3.id, task.task_id);
    assert_eq!(v3.method, "session.prompt");
    let prompt: SessionPrompt = v3.decode_params().unwrap();
    assert_eq!(prompt.session_id.as_deref(), Some("local-session"));
    assert_eq!(prompt.expected_focus_epoch, 42);
    assert_eq!(prompt.idempotency_key, task.task_id);
    assert!(prompt.text.contains("Update the test notes"));
    assert!(
        bridge
            .decide_step_up(&challenge.task_id, &challenge.nonce, true, 130)
            .is_err()
    );
}

#[test]
fn step_up_challenge_expires_before_dispatch() {
    let workspace = TempWorkspace::new();
    let ceiling = MeshLocalCeiling {
        allow_write: true,
        allowed_workspace_roots: vec![workspace.root()],
        ..MeshLocalCeiling::default()
    };
    let mut bridge = connect_bridge(ceiling);
    let MeshBridgeAction::StepUp(challenge) = bridge
        .handle_inbound(MeshWireFrame::TaskDispatch(workspace.write_task()), 110)
        .unwrap()
    else {
        panic!("expected a Step-up challenge");
    };
    assert!(
        bridge
            .decide_step_up(
                &challenge.task_id,
                &challenge.nonce,
                true,
                challenge.expires_at_ms
            )
            .is_err()
    );
}

#[test]
fn worker_guest_file_write_fixture_dispatches_only_after_local_step_up() {
    let workspace = TempWorkspace::new();
    let ceiling = MeshLocalCeiling {
        allow_write: true,
        require_step_up_for_writes: false,
        allowed_workspace_roots: vec![workspace.root()],
        ..MeshLocalCeiling::default()
    };
    let worker_dispatch = concat!(
        r#"{"type":"task_dispatch","taskId":"save-note","expiresAt":5000,"#,
        r#""ephemeral":true,"deviceId":"node-a","capability":"filesystem","requiredCapabilities":["filesystem"],"#,
        r#""operation":"write","summary":"Save the project note","payload":{"path":"notes.md","text":"example"}}"#
    );
    let mut bridge = connect_bridge(ceiling);
    let MeshBridgeAction::StepUp(challenge) = bridge
        .handle_inbound(decode_mesh_frame(worker_dispatch).unwrap(), 110)
        .unwrap()
    else {
        panic!("a guest write must wait for local Step-up Approval");
    };
    let MeshBridgeAction::Dispatch(request) = bridge
        .decide_step_up(&challenge.task_id, &challenge.nonce, true, 115)
        .unwrap()
    else {
        panic!("approved file write must dispatch");
    };
    assert_eq!(request.workspace_path, workspace.root().join("notes.md"));
    assert!(request.access.write && request.ephemeral);
    assert!(matches!(
        request.command,
        RpcCommand::Prompt { message, .. }
            if message.contains("notes.md") && message.contains("example")
    ));
    assert!(!request.workspace_path.exists());
}

#[test]
fn network_permission_requires_an_explicit_grant_and_step_up() {
    let workspace = TempWorkspace::new();
    let ceiling = MeshLocalCeiling {
        allow_write: true,
        require_step_up_for_writes: false,
        allowed_workspace_roots: vec![workspace.root()],
        ..MeshLocalCeiling::default()
    };
    let mut task = workspace.write_task();
    task.payload
        .as_mut()
        .unwrap()
        .insert("network".into(), true.into());
    assert!(ceiling.validate_task_request(&task).is_err());
    let ceiling = MeshLocalCeiling {
        allow_network: true,
        ..ceiling
    };
    assert_eq!(
        ceiling.validate_task_request(&task).unwrap(),
        MeshAdmission::StepUpRequired
    );

    let mut bridge = connect_bridge(ceiling);
    let MeshBridgeAction::StepUp(challenge) = bridge
        .handle_inbound(MeshWireFrame::TaskDispatch(task), 110)
        .unwrap()
    else {
        panic!("network access must wait for Step-up Approval");
    };
    let MeshBridgeAction::Dispatch(request) = bridge
        .decide_step_up(&challenge.task_id, &challenge.nonce, true, 115)
        .unwrap()
    else {
        panic!("approved network access must dispatch");
    };
    assert!(request.access.network);
    assert!(request.access.write);
    assert!(!request.access.execute);
}

#[test]
fn reconnect_delays_are_capped_and_heartbeat_timeout_is_inclusive() {
    let policy = MeshReconnectPolicy {
        initial_delay: Duration::from_millis(100),
        max_delay: Duration::from_millis(750),
        max_jitter: Duration::ZERO,
        heartbeat_timeout: Duration::from_secs(60),
    };
    for (attempt, expected_ms) in [(0, 100), (1, 200), (2, 400), (3, 750), (u32::MAX, 750)] {
        assert_eq!(
            policy.reconnect_delay(attempt, 0),
            Duration::from_millis(expected_ms)
        );
    }
    assert!(!policy.heartbeat_timed_out(Duration::from_millis(59_999)));
    assert!(policy.heartbeat_timed_out(Duration::from_secs(60)));

    let with_jitter = MeshReconnectPolicy {
        max_jitter: Duration::from_millis(20),
        ..policy
    };
    let delay = with_jitter.reconnect_delay(1, 99);
    assert_eq!(delay, with_jitter.reconnect_delay(1, 99));
    assert!(delay.abs_diff(Duration::from_millis(200)) <= Duration::from_millis(20));
    assert!(with_jitter.reconnect_delay(u32::MAX, 99) <= with_jitter.max_delay);
}

#[test]
fn guest_blocks_credential_storage_before_the_write_callback() {
    let workspace = TempWorkspace::new();
    let credential = workspace.0.join("device-credential");
    let guest = MeshRelayBridge::new("node-a", MeshLocalCeiling::default(), true);
    assert!(
        guest
            .persist_device_credential(|| fs::write(&credential, "fixture"))
            .is_err()
    );
    assert!(!credential.exists());

    let device = MeshRelayBridge::new("node-a", MeshLocalCeiling::default(), false);
    device
        .persist_device_credential(|| fs::write(&credential, "fixture"))
        .unwrap();
    assert_eq!(fs::read_to_string(&credential).unwrap(), "fixture");
}
