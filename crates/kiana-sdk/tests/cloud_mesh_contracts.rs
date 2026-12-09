use kiana_sdk::gateway::{
    GatewayConfigError, GatewayRequestError, GatewayRouteDecision, QuotaSnapshot,
    UpstreamGatewayConfig, UpstreamGatewayKind, UpstreamGatewayRouter,
};
use kiana_sdk::identity::{
    DeviceKeyRecord, EphemeralSessionPolicy, LoginMode, MAX_STEP_UP_ATTEMPTS,
    StepUpApprovalChallenge, StepUpApprovalError,
};
use kiana_sdk::mesh::{
    E2eeAlgorithm, E2eeEnvelope, E2eeReplayWindow, LocalPolicyCeiling, MAX_MESH_FRAME_BYTES,
    MeshFrame, MeshPermission, MeshProtocolError, MeshTaskStatus, RemoteTaskAccess,
};
use kiana_sdk::sync::{
    ConfigLayer, MAX_SYNC_REVISION, MemoryLayer, SharingPolicy, SyncDestination, SyncEnvelope,
    SyncEnvelopeError, SyncMergeError, SyncWireError, merge_revision,
};
use serde_json::{Value, json};

const PRIMARY: &str = "https://primary.example";
const BACKUP_A: &str = "https://backup-a.example";
const BACKUP_B: &str = "https://backup-b.example";

fn gateway_config() -> UpstreamGatewayConfig {
    UpstreamGatewayConfig {
        kind: UpstreamGatewayKind::NewApi,
        base_url: format!("{PRIMARY}/"),
        api_key_ref: "secret-store/gateway".into(),
        channel_group: Some("mobile".into()),
        timeout_ms: 1_000,
        fallback_endpoints: vec![BACKUP_A.into(), BACKUP_B.into()],
    }
}

#[test]
fn gateway_fails_over_in_order_and_reopens_at_exact_deadline() {
    let mut router = UpstreamGatewayRouter::new(gateway_config(), 50).unwrap();
    let primary = GatewayRouteDecision::Primary {
        base_url: PRIMARY.into(),
    };
    let fallback_a = GatewayRouteDecision::Fallback {
        base_url: BACKUP_A.into(),
    };
    let fallback_b = GatewayRouteDecision::Fallback {
        base_url: BACKUP_B.into(),
    };
    assert_eq!(router.route(100), primary);
    assert!(!router.record_failure("https://unknown.example", 100));
    assert!(router.record_failure(&format!("{PRIMARY}/"), 100));
    assert_eq!(router.route(100), fallback_a);
    assert!(router.record_failure(BACKUP_A, 101));
    assert_eq!(router.route(101), fallback_b);
    assert!(router.record_failure(BACKUP_B, 102));
    assert_eq!(
        router.route(149),
        GatewayRouteDecision::Unavailable { retry_at_ms: 150 }
    );
    assert_eq!(router.route(150), primary);
    assert!(router.record_failure(PRIMARY, 150));
    assert!(router.record_failure(PRIMARY, 120));
    assert_eq!(router.route(151), fallback_a);
    assert_eq!(router.route(199), fallback_a);
    assert_eq!(router.route(200), primary);
}

#[test]
fn gateway_rejects_duplicate_endpoints_and_unsafe_request_values() {
    let mut config = gateway_config();
    config.fallback_endpoints = vec![PRIMARY.into()];
    assert!(matches!(
        UpstreamGatewayRouter::new(config, 10),
        Err(GatewayConfigError::DuplicateBaseUrl { index: 1 })
    ));

    let config = gateway_config();
    for invalid_key in ["", "fake\r\nx-injected: header", "spaced token", "a=b"] {
        assert!(matches!(
            config.build_request_headers(invalid_key),
            Err(GatewayRequestError::InvalidApiKey)
        ));
    }
    assert_eq!(
        config.build_query_payload(&json!([1, 2])),
        Err(GatewayRequestError::ExpectedQueryObject)
    );
}

#[test]
fn gateway_allows_plain_http_only_for_explicit_development_loopbacks() {
    for accepted in [
        "http://localhost:8080/v1/",
        "http://127.0.0.1/v1",
        "http://[::1]:8080",
        "https://upstream.example/v1",
        "https://[2001:db8::1]:443/v1",
    ] {
        let config = UpstreamGatewayConfig {
            base_url: accepted.into(),
            ..gateway_config()
        };
        assert!(
            config.build_request_headers("test-key").is_ok(),
            "{accepted}"
        );
        let router = UpstreamGatewayRouter::new(config, 10).unwrap();
        assert_eq!(router.config().base_url, accepted.trim_end_matches('/'));
    }

    for rejected in [
        "http://upstream.example",
        "http://localhost.example",
        "http://localhost.",
        "http://127.1",
        "http://[0:0:0:0:0:0:0:1]",
        "http://localhost:65536",
        "http://localhost:",
        "http://localhost@upstream.example",
        "http://%6cocalhost",
        "http://localhost\\v1",
        "http://localhost\n/v1",
        "http://localhost?x=1",
        "http://localhost#fragment",
        "http:///localhost",
        "https://[not-an-ip]",
    ] {
        let config = UpstreamGatewayConfig {
            fallback_endpoints: vec![rejected.into()],
            ..gateway_config()
        };
        assert!(
            matches!(
                config.build_request_headers("test-key"),
                Err(GatewayRequestError::InvalidBaseUrl { index: 1 })
            ),
            "{rejected}"
        );
        assert!(
            matches!(
                UpstreamGatewayRouter::new(config, 10),
                Err(GatewayConfigError::InvalidBaseUrl { index: 1 })
            ),
            "{rejected}"
        );
    }
}

#[test]
fn gateway_cooldown_does_not_reopen_early_at_the_clock_limit() {
    let mut config = gateway_config();
    config.fallback_endpoints.clear();
    let mut router = UpstreamGatewayRouter::new(config, 50).unwrap();
    assert!(router.record_failure(PRIMARY, u64::MAX - 49));
    assert_eq!(
        router.route(u64::MAX),
        GatewayRouteDecision::Unavailable {
            retry_at_ms: u64::MAX,
        }
    );
}

#[test]
fn gateway_headers_payload_and_quota_use_canonical_json() {
    let config = gateway_config();
    assert_eq!(config.kind.quota_path(), Some("/api/usage/token/"));
    assert_eq!(UpstreamGatewayKind::Sub2Api.quota_path(), Some("/v1/usage"));
    assert_eq!(UpstreamGatewayKind::OpenAiCompatible.quota_path(), None);
    let headers = config.build_request_headers("test-key").unwrap();
    assert_eq!(
        headers.as_pairs(),
        [
            ("authorization", "Bearer test-key"),
            ("content-type", "application/json"),
        ]
    );
    assert!(!format!("{headers:?}").contains("test-key"));
    assert_eq!(headers.to_json(), r#"{"content-type":"application/json"}"#);
    assert_eq!(
        config
            .build_query_payload(&json!({"10": 1.0, "2": -0.0, "query": "\n你好"}))
            .unwrap(),
        r#"{"2":0,"10":1,"query":"\n你好"}"#
    );
    let mut quota = QuotaSnapshot {
        remaining_quota: 12.0,
        used_quota: 0.000001,
        currency_unit: "credits".into(),
        rate_limit_rpm: Some(50),
        checked_at_ms: 100,
    };
    assert_eq!(
        quota.to_json().unwrap(),
        concat!(
            r#"{"remaining_quota":12,"used_quota":0.000001,"currency_unit":"credits","#,
            r#""rate_limit_rpm":50,"checked_at_ms":100}"#
        )
    );
    quota.remaining_quota = f64::INFINITY;
    assert!(quota.to_json().is_err());
}

#[test]
fn guest_blocks_persistence_and_requires_cleanup_at_expiry_or_exit() {
    let policy = EphemeralSessionPolicy::new(2);
    assert!(policy.zero_disk_writes());
    assert!(!policy.permits_disk_write());
    assert!(policy.ram_only_tokens());
    assert!(policy.require_step_up_for_remote_write());
    assert!(!policy.requires_cleanup(100, 2_099, false));
    assert!(policy.requires_cleanup(100, 2_100, false));
    assert!(policy.requires_cleanup(100, 101, true));
    assert!(policy.requires_cleanup(100, 99, false));
    assert!(EphemeralSessionPolicy::new(0).is_expired(100, 100));
    assert_eq!(LoginMode::EphemeralGuest.to_json(), r#""ephemeral_guest""#);

    let wire = policy.to_json().unwrap();
    assert_eq!(
        wire,
        r#"{"zero_disk_writes":true,"ram_only_tokens":true,"require_step_up_for_remote_write":true,"ttl_secs":2}"#
    );
    assert_eq!(
        serde_json::from_str::<EphemeralSessionPolicy>(&wire).unwrap(),
        policy
    );
    for flag in [
        "zero_disk_writes",
        "ram_only_tokens",
        "require_step_up_for_remote_write",
    ] {
        let mut downgraded: Value = serde_json::from_str(&wire).unwrap();
        downgraded[flag] = Value::Bool(false);
        assert!(serde_json::from_value::<EphemeralSessionPolicy>(downgraded).is_err());
    }
    assert!(EphemeralSessionPolicy::new(u64::MAX).to_json().is_err());
}

#[test]
fn device_record_requires_current_enrollment_and_well_formed_key() {
    let mut device = DeviceKeyRecord {
        device_id: "mobile-a".into(),
        public_key_ed25519_hex: "ab".repeat(32),
        platform: "android".into(),
        enrolled_at_ms: 25,
        revoked: false,
    };
    assert!(!device.is_active_at(24));
    assert!(device.is_active_at(25));
    assert_eq!(
        serde_json::from_str::<DeviceKeyRecord>(&device.to_json().unwrap()).unwrap(),
        device
    );
    device.revoked = true;
    assert!(!device.is_active_at(25));
    device.revoked = false;
    device.public_key_ed25519_hex.replace_range(..1, "g");
    assert!(!device.is_active_at(25));
    device.enrolled_at_ms = u64::MAX;
    assert!(device.to_json().is_err());
}

#[test]
fn step_up_is_bound_to_device_action_and_nonce_and_consumed_once() {
    let mut challenge =
        StepUpApprovalChallenge::new("mobile-a", "digest-write-a", "nonce-a", 10, 20).unwrap();
    assert_eq!(
        challenge.to_json(),
        concat!(
            r#"{"approval_device_id":"mobile-a","action_digest":"digest-write-a","#,
            r#""nonce":"nonce-a","issued_at_ms":10,"expires_at_ms":20}"#
        )
    );
    assert_eq!(
        challenge.decision_signing_payload("task-a", true),
        concat!(
            r#"{"type":"approval-decision","task_id":"task-a","approval_device_id":"mobile-a","#,
            r#""action_digest":"digest-write-a","nonce":"nonce-a","issued_at_ms":10,"#,
            r#""expires_at_ms":20,"approved":true}"#
        )
    );
    assert_ne!(
        challenge.decision_signing_payload("task-a", true),
        challenge.decision_signing_payload("task-a", false)
    );
    assert_eq!(
        challenge.consume("mobile-b", "digest-write-a", "nonce-a", 11),
        Err(StepUpApprovalError::Mismatch)
    );
    assert_eq!(
        challenge.consume("mobile-a", "digest-write-b", "nonce-a", 11),
        Err(StepUpApprovalError::Mismatch)
    );
    assert_eq!(
        challenge.consume("mobile-a", "digest-write-a", "nonce-b", 11),
        Err(StepUpApprovalError::Mismatch)
    );
    assert_eq!(
        challenge.consume("mobile-a", "digest-write-a", "nonce-a", 9),
        Err(StepUpApprovalError::Expired)
    );
    assert_eq!(
        challenge.consume("mobile-a", "digest-write-a", "nonce-a", 10),
        Ok(())
    );
    assert_eq!(
        challenge.consume("mobile-a", "digest-write-a", "nonce-a", 12),
        Err(StepUpApprovalError::AlreadyConsumed)
    );
}

#[test]
fn step_up_locks_on_the_last_failed_attempt() {
    let mut challenge =
        StepUpApprovalChallenge::new("mobile-a", "digest-write-a", "nonce-a", 10, 20).unwrap();
    for _ in 1..MAX_STEP_UP_ATTEMPTS {
        assert_eq!(
            challenge.consume("mobile-a", "digest-write-a", "nonce", 11),
            Err(StepUpApprovalError::Mismatch)
        );
    }
    assert_eq!(
        challenge.consume("mobile-a", "digest-write-a", "nonce-a\0", 11),
        Err(StepUpApprovalError::AttemptsExhausted)
    );
    for time in [12, 19, 20] {
        assert_eq!(
            challenge.consume("mobile-a", "digest-write-a", "nonce-a", time),
            Err(StepUpApprovalError::AttemptsExhausted)
        );
    }
}

#[test]
fn step_up_expiration_is_terminal_after_the_deadline() {
    let mut challenge =
        StepUpApprovalChallenge::new("mobile-a", "digest-write-a", "nonce-a", 10, 20).unwrap();
    for time in [20, 19] {
        assert_eq!(
            challenge.consume("mobile-a", "digest-write-a", "nonce-a", time),
            Err(StepUpApprovalError::Expired)
        );
    }
    assert!(matches!(
        StepUpApprovalChallenge::new("mobile-a", "digest-write-a", "nonce-a", 10, 10),
        Err(StepUpApprovalError::InvalidChallenge)
    ));
    assert!(matches!(
        StepUpApprovalChallenge::new("mobile-a", "digest-write-a", "nonce-a", 10, u64::MAX),
        Err(StepUpApprovalError::InvalidChallenge)
    ));
}

#[test]
fn cloud_upload_requires_local_opt_in_and_the_exact_project_scope() {
    let mut policy = SharingPolicy::default();
    let account = SyncDestination::Account;
    let team = SyncDestination::Project {
        project_id: "project-a",
        trust_scope: "team-engineering",
    };
    let other_project = SyncDestination::Project {
        project_id: "project-b",
        trust_scope: "team-engineering",
    };
    let other_team = SyncDestination::Project {
        project_id: "project-a",
        trust_scope: "team-operations",
    };
    for layer in [
        MemoryLayer::UserGlobal,
        MemoryLayer::ProjectShared,
        MemoryLayer::DeviceLocal,
        MemoryLayer::EphemeralSession,
    ] {
        for destination in [account, team] {
            assert!(!policy.permits_memory_upload(layer, destination));
        }
    }
    for layer in [ConfigLayer::PortableProfile, ConfigLayer::MachineLocal] {
        for destination in [account, team] {
            assert!(!policy.permits_config_upload(layer, destination));
        }
    }

    policy.set_user_global(true);
    policy.set_portable_profile(true);
    assert!(policy.allow_project("project-a", "team-engineering"));
    assert!(!policy.allow_project("project-a", "team-engineering"));
    assert!(!policy.allow_project("project-a", " "));
    assert!(!policy.allow_project("", "team-engineering"));
    assert!(policy.permits_memory_upload(MemoryLayer::UserGlobal, account));
    assert!(policy.permits_memory_upload(MemoryLayer::ProjectShared, team));
    for destination in [account, other_project, other_team] {
        assert!(!policy.permits_memory_upload(MemoryLayer::ProjectShared, destination));
    }
    for destination in [account, team, other_project, other_team] {
        assert!(!policy.permits_memory_upload(MemoryLayer::DeviceLocal, destination));
        assert!(!policy.permits_memory_upload(MemoryLayer::EphemeralSession, destination));
        assert!(!policy.permits_config_upload(ConfigLayer::MachineLocal, destination));
    }
    assert!(!policy.permits_memory_upload(MemoryLayer::UserGlobal, team));
    assert!(policy.permits_config_upload(ConfigLayer::PortableProfile, account));
    assert!(!policy.permits_config_upload(ConfigLayer::PortableProfile, team));
}

fn live_revision(revision: u64) -> SyncEnvelope<Value> {
    SyncEnvelope {
        revision,
        device_id: "desktop-a".into(),
        content_hash: "digest-live".into(),
        tombstone: false,
        content: Some(json!({"10": 1.0, "2": 0.000001, "label": "\n路径", "01": true})),
    }
}

#[test]
fn sync_cas_reports_conflicts_and_keeps_tombstone_revision() {
    let initial = live_revision(1);
    assert_eq!(merge_revision(0, 0, &initial), Ok(1));
    let deleted: SyncEnvelope<Value> = SyncEnvelope {
        revision: 3,
        device_id: "mobile-b".into(),
        content_hash: "digest-deleted".into(),
        tombstone: true,
        content: None,
    };
    assert_eq!(merge_revision(1, 1, &deleted), Ok(3));
    assert_eq!(
        merge_revision(3, 1, &live_revision(4)),
        Err(SyncMergeError::Conflict {
            current: 3,
            expected: 1,
        })
    );
    for stale in [initial, live_revision(3)] {
        assert_eq!(
            merge_revision(3, 3, &stale),
            Err(SyncMergeError::NonMonotonic {
                current: 3,
                incoming: stale.revision,
            })
        );
    }
    assert_eq!(merge_revision(3, 3, &live_revision(4)), Ok(4));
    let deleted_json = deleted.to_json().unwrap();
    assert_eq!(
        deleted_json,
        r#"{"revision":3,"device_id":"mobile-b","content_hash":"digest-deleted","tombstone":true}"#
    );
    assert_eq!(SyncEnvelope::from_json(&deleted_json).unwrap(), deleted);
}

#[test]
fn sync_encoding_preserves_js_order_precision_and_live_nulls() {
    let record = live_revision(MAX_SYNC_REVISION);
    let wire = record.to_json().unwrap();
    assert_eq!(
        wire,
        concat!(
            r#"{"revision":9007199254740991,"device_id":"desktop-a","content_hash":"digest-live","tombstone":false,"#,
            r#""content":{"2":0.000001,"10":1,"label":"\n路径","01":true}}"#
        )
    );
    let decoded: SyncEnvelope<Value> = SyncEnvelope::from_json(&wire).unwrap();
    assert_eq!(decoded.revision, MAX_SYNC_REVISION);
    assert_eq!(decoded.to_json().unwrap(), wire);

    let null_record = SyncEnvelope {
        content: Some(Value::Null),
        ..live_revision(1)
    };
    let decoded = SyncEnvelope::from_json(&null_record.to_json().unwrap()).unwrap();
    assert_eq!(decoded, null_record);
}

#[test]
fn sync_merge_and_encoding_reject_malformed_envelopes() {
    let mut record = live_revision(0);
    assert_eq!(
        merge_revision(0, 0, &record),
        Err(SyncEnvelopeError::InvalidRevision.into())
    );
    record.revision = MAX_SYNC_REVISION + 1;
    assert!(record.to_json().is_err());
    record.revision = 1;
    record.tombstone = true;
    assert_eq!(record.validate(), Err(SyncEnvelopeError::InvalidContent));
    record.tombstone = false;
    record.content = None;
    assert_eq!(record.validate(), Err(SyncEnvelopeError::InvalidContent));
    record.content = Some(Value::Null);
    record.content_hash.clear();
    assert_eq!(record.validate(), Err(SyncEnvelopeError::MissingMetadata));

    assert!(matches!(
        SyncEnvelope::<Value>::from_json(concat!(
            r#"{"revision":1,"device_id":"desktop-a","content_hash":"digest-deleted","#,
            r#""tombstone":true,"content":null}"#
        )),
        Err(SyncWireError::InvalidEnvelope(
            SyncEnvelopeError::InvalidContent
        ))
    ));
}
#[test]
fn mesh_clips_permissions_paths_and_tools_to_receiving_device_policy() {
    use MeshPermission::{Execute, Network, ReadWorkspace, WriteWorkspace};

    let parent = std::env::current_dir().unwrap();
    let trusted = parent.join("workspace");
    let sibling = parent.join("workspace-other");
    let ceiling = LocalPolicyCeiling::new(
        [ReadWorkspace, WriteWorkspace],
        [trusted.clone()],
        ["edit".into(), "patch".into()],
    )
    .unwrap();
    let requested = RemoteTaskAccess {
        permissions: [ReadWorkspace, WriteWorkspace, Execute, Network].into(),
        workspace_paths: ["parent".into(), "linked-out".into(), "unresolved".into()].into(),
        write_tools: ["edit".into(), "shell".into()].into(),
    };
    let effective = ceiling.clamp(&requested, |path| match path {
        "parent" => Some(parent.clone()),
        "linked-out" => Some(sibling.clone()),
        _ => None,
    });
    assert_eq!(
        effective.permissions(),
        &[ReadWorkspace, WriteWorkspace].into()
    );
    assert_eq!(effective.workspace_roots(), &[trusted.clone()].into());
    assert_eq!(effective.write_tools(), &["edit".into()].into());
    assert!(effective.allows_read(&trusted.join("a.txt")));
    assert!(effective.allows_write(&trusted.join("a.txt"), "edit"));
    assert!(!effective.allows_write(&trusted.join("a.txt"), "patch"));
    assert!(!effective.allows_write(&trusted.join("a.txt"), "shell"));
    assert!(!effective.allows_write(&trusted.join("../outside.txt"), "edit"));
    assert!(!effective.allows_write(&sibling.join("a.txt"), "edit"));
    assert!(!effective.allows_read(&parent));
    assert!(!effective.allows_execute(&trusted));

    let default_effective = LocalPolicyCeiling::default().clamp(&requested, |_| {
        panic!("default ceiling must not resolve remote paths")
    });
    assert!(default_effective.permissions().is_empty());
    assert!(default_effective.workspace_roots().is_empty());
    assert!(default_effective.write_tools().is_empty());
}

#[test]
fn mesh_drops_path_permissions_when_no_safe_match_exists() {
    use MeshPermission::{ReadWorkspace, WriteWorkspace};

    let trusted = std::env::current_dir().unwrap().join("workspace");
    let ceiling = LocalPolicyCeiling::new(
        [ReadWorkspace, WriteWorkspace],
        [trusted.clone()],
        ["edit".into()],
    )
    .unwrap();
    let requested = RemoteTaskAccess {
        permissions: [ReadWorkspace, WriteWorkspace].into(),
        workspace_paths: ["workspace".into()].into(),
        write_tools: ["edit".into()].into(),
    };
    for invalid in [None, Some(trusted.join("../outside"))] {
        let effective = ceiling.clamp(&requested, |_| invalid.clone());
        assert!(effective.permissions().is_empty());
        assert!(effective.workspace_roots().is_empty());
        assert!(effective.write_tools().is_empty());
    }
    let denied_tool = RemoteTaskAccess {
        write_tools: ["shell".into()].into(),
        ..requested
    };
    let effective = ceiling.clamp(&denied_tool, |_| Some(trusted.clone()));
    assert!(effective.allows_read(&trusted));
    assert!(!effective.allows_write(&trusted, "edit"));
    assert!(!effective.permissions().contains(&WriteWorkspace));
}

#[cfg(windows)]
#[test]
fn mesh_rejects_windows_network_device_and_ambiguous_paths_before_resolution() {
    use std::path::{Path, PathBuf};

    let trusted = PathBuf::from(r"C:\workspace");
    let ceiling =
        LocalPolicyCeiling::new([MeshPermission::ReadWorkspace], [trusted.clone()], []).unwrap();
    let mut requested = RemoteTaskAccess {
        permissions: [MeshPermission::ReadWorkspace].into(),
        workspace_paths: ["workspace".into()].into(),
        ..Default::default()
    };
    let effective = ceiling.clamp(&requested, |_| Some(trusted.clone()));
    assert!(effective.allows_read(&trusted.join("file")));
    let invalid_paths = [
        r"\\host\share\workspace",
        r"\\?\UNC\host\share\workspace",
        r"//host/share/workspace",
        r"\\.\C:\workspace",
        r"C:\workspace.\file",
        r"C:\workspace \file",
        r"C:\workspace\file..",
        r"C:\workspace\file  ",
        r"C:\workspace\.",
        r"C:\workspace\.\",
        r"C:\workspace\.\file",
        r"relative.\file",
    ];
    for invalid in invalid_paths {
        assert!(LocalPolicyCeiling::new([], [PathBuf::from(invalid)], []).is_err());
        let filtered = ceiling.clamp(&requested, |_| Some(PathBuf::from(invalid)));
        assert!(filtered.permissions().is_empty(), "{invalid}");
        assert!(!effective.allows_read(Path::new(invalid)), "{invalid}");
    }
    for invalid in invalid_paths {
        requested.workspace_paths = [invalid.into()].into();
        assert!(
            ceiling
                .clamp(&requested, |_| panic!("unsafe path passed to resolver"))
                .permissions()
                .is_empty(),
            "{invalid}"
        );
    }
    assert!(LocalPolicyCeiling::new([], [PathBuf::from(r"\\?\C:\workspace")], []).is_ok());
}

fn e2ee_envelope(aad_seq: u64) -> E2eeEnvelope {
    E2eeEnvelope {
        algorithm: E2eeAlgorithm::X25519ChaCha20Poly1305V1,
        ephemeral_pub_b64: "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=".into(),
        nonce_b64: "AAAAAAAAAAAAAAAA".into(),
        ciphertext_b64: "AAAAAAAAAAAAAAAAAAAAAA==".into(),
        aad_seq,
    }
}

#[test]
fn e2ee_accepts_only_advancing_authenticated_sequences() {
    let mut replay = E2eeReplayWindow::default();
    assert!(replay.check(&e2ee_envelope(4)).is_ok());
    assert_eq!(replay.last_accepted(), None);
    replay.accept_authenticated(&e2ee_envelope(0)).unwrap();
    replay.accept_authenticated(&e2ee_envelope(2)).unwrap();
    for rejected in [1, 2] {
        assert!(matches!(
            replay.accept_authenticated(&e2ee_envelope(rejected)),
            Err(MeshProtocolError::Replay { received, last_accepted: 2 }) if received == rejected
        ));
    }
    assert_eq!(replay.last_accepted(), Some(2));
    let max_exact = (1_u64 << 53) - 1;
    replay
        .accept_authenticated(&e2ee_envelope(max_exact))
        .unwrap();
    assert!(matches!(
        replay.accept_authenticated(&e2ee_envelope(max_exact + 1)),
        Err(MeshProtocolError::UnsafeWireInteger(_))
    ));
    assert_eq!(replay.last_accepted(), Some(max_exact));
}

#[test]
fn e2ee_json_fixes_algorithm_and_rejects_nonportable_sequence() {
    let envelope = e2ee_envelope(7);
    let wire = envelope.to_json().unwrap();
    assert_eq!(
        wire,
        concat!(
            r#"{"algorithm":"x25519-chacha20poly1305-v1","ephemeral_pub_b64":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=","#,
            r#""nonce_b64":"AAAAAAAAAAAAAAAA","ciphertext_b64":"AAAAAAAAAAAAAAAAAAAAAA==","aad_seq":7}"#
        )
    );
    assert_eq!(E2eeEnvelope::from_json(&wire).unwrap(), envelope);
    assert!(E2eeEnvelope::from_json(&wire.replace("poly1305-v1", "poly1305-v2")).is_err());
    assert!(matches!(
        E2eeEnvelope::from_json(&wire.replace(r#""aad_seq":7"#, r#""aad_seq":9007199254740992"#)),
        Err(MeshProtocolError::UnsafeWireInteger(_))
    ));
    assert!(e2ee_envelope(1_u64 << 53).to_json().is_err());
}

#[test]
fn e2ee_rejects_invalid_base64_and_enforces_decoded_field_lengths() {
    use kiana_json::js_object::stringify;

    let mut envelope = e2ee_envelope(7);
    envelope.ephemeral_pub_b64.pop();
    assert!(envelope.to_json().is_ok());
    let largest = E2eeEnvelope {
        ciphertext_b64: "A".repeat(MAX_MESH_FRAME_BYTES - 1_024),
        ..envelope.clone()
    };
    let frame = MeshFrame::EncryptedPayload {
        envelope: largest.clone(),
    };
    assert_eq!(
        MeshFrame::from_json(&frame.to_json().unwrap()).unwrap(),
        frame
    );
    assert_eq!(
        E2eeEnvelope::from_json(&largest.to_json().unwrap()).unwrap(),
        largest
    );
    for (field, malformed) in [
        ("ephemeral_pub_b64", "AQ==".into()),
        ("nonce_b64", "AAAAAAAAAAAAAAA".into()),
        ("nonce_b64", "AAAA!AAAAAAAAAAA".into()),
        ("ciphertext_b64", "AA==".into()),
        ("ciphertext_b64", "AAAAAAAAAAAAAAAAAAAAAB==".into()),
        ("ciphertext_b64", "A".repeat(MAX_MESH_FRAME_BYTES - 1_020)),
    ] {
        let mut wire_value = json!(&envelope);
        wire_value[field] = malformed.into();
        let malformed_envelope: E2eeEnvelope = serde_json::from_value(wire_value.clone()).unwrap();
        let frame = MeshFrame::EncryptedPayload {
            envelope: malformed_envelope.clone(),
        };
        let mut replay = E2eeReplayWindow::default();
        for error in [
            malformed_envelope.to_json().unwrap_err(),
            E2eeEnvelope::from_json(&stringify(&wire_value)).unwrap_err(),
            frame.to_json().unwrap_err(),
            MeshFrame::from_json(&stringify(
                &json!({"type":"encrypted-payload","envelope":wire_value}),
            ))
            .unwrap_err(),
            replay
                .accept_authenticated(&malformed_envelope)
                .unwrap_err(),
        ] {
            assert!(
                matches!(error, MeshProtocolError::InvalidEnvelopeEncoding(actual) if actual == field)
            );
        }
        assert_eq!(replay.last_accepted(), None);
    }
}

#[test]
fn mesh_frame_cap_counts_original_and_serialized_utf8_bytes() {
    let frame = |message| MeshFrame::TaskTerminal {
        task_id: "task-a".into(),
        status: MeshTaskStatus::Succeeded,
        message: Some(message),
    };
    let remaining = MAX_MESH_FRAME_BYTES - frame(String::new()).to_json().unwrap().len();
    let message = "é".repeat(remaining / 2) + &"a".repeat(remaining % 2);
    let exact = frame(message.clone());
    let exact_json = exact.to_json().unwrap();
    assert_eq!(exact_json.len(), MAX_MESH_FRAME_BYTES);
    assert_eq!(MeshFrame::from_json(&exact_json).unwrap(), exact);

    for error in [
        MeshFrame::from_json(&(exact_json + " ")).unwrap_err(),
        frame(message + "a").to_json().unwrap_err(),
        E2eeEnvelope::from_json(&" ".repeat(MAX_MESH_FRAME_BYTES + 1)).unwrap_err(),
    ] {
        assert!(
            matches!(error, MeshProtocolError::FrameTooLarge { size } if size == MAX_MESH_FRAME_BYTES + 1)
        );
    }
}

#[test]
fn mesh_frames_encode_all_eight_variants_and_round_trip() {
    let task_id = "task-a".to_owned();
    let approval_device_id = "mobile-a".to_owned();
    let frames = [
        (
            "device-hello",
            MeshFrame::DeviceHello {
                device_id: "desktop-a".into(),
                protocol_version: 1,
                supports_e2ee: true,
            },
        ),
        (
            "heartbeat",
            MeshFrame::Heartbeat {
                device_id: "desktop-a".into(),
                sent_at_ms: 50,
            },
        ),
        (
            "task-dispatch",
            MeshFrame::TaskDispatch {
                task_id: task_id.clone(),
                target_device_id: "desktop-a".into(),
                prompt: "review".into(),
                requested_access: RemoteTaskAccess::default(),
            },
        ),
        (
            "approval-challenge",
            MeshFrame::ApprovalChallenge {
                task_id: task_id.clone(),
                approval_device_id: approval_device_id.clone(),
                action_digest: "digest-a".into(),
                nonce: "nonce-a".into(),
                issued_at_ms: 10,
                expires_at_ms: 20,
            },
        ),
        (
            "approval-decision",
            MeshFrame::ApprovalDecision {
                task_id: task_id.clone(),
                approval_device_id,
                action_digest: "digest-a".into(),
                nonce: "nonce-a".into(),
                approved: true,
                signature_ed25519_hex: "ab".repeat(64),
            },
        ),
        (
            "stream-chunk",
            MeshFrame::StreamChunk {
                task_id: task_id.clone(),
                seq: 3,
                chunk: json!({"10": 1.0, "2": 0.000001}),
            },
        ),
        (
            "task-terminal",
            MeshFrame::TaskTerminal {
                task_id,
                status: MeshTaskStatus::Succeeded,
                message: None,
            },
        ),
        (
            "encrypted-payload",
            MeshFrame::EncryptedPayload {
                envelope: e2ee_envelope(7),
            },
        ),
    ];
    for (kind, frame) in frames {
        let wire = frame.to_json().unwrap();
        assert!(wire.starts_with(&format!(r#"{{"type":"{kind}","#)));
        if kind == "stream-chunk" {
            assert_eq!(
                wire,
                r#"{"type":"stream-chunk","task_id":"task-a","seq":3,"chunk":{"2":0.000001,"10":1}}"#
            );
        }
        assert_eq!(
            MeshFrame::from_json(&wire).unwrap().to_json().unwrap(),
            wire
        );
    }
}
