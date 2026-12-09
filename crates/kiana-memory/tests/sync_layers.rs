//! 四层记忆的共享边界、跨设备合并与同步信封验收。

use std::collections::BTreeSet;

use kiana_json::js_object::stringify;
use kiana_memory::content_digest;
use kiana_memory::sync_layers::{
    MemoryLayer, MemorySharingPolicy, MemorySyncEnvelope, SyncMergeOutcome, build_outbound_batch,
    merge_inbound_envelope,
};
use serde_json::Value;

fn enabled_policy() -> MemorySharingPolicy {
    MemorySharingPolicy {
        allow_user_global_sync: true,
        allowed_project_ids: BTreeSet::from(["team-a".to_owned()]),
    }
}

fn live_entry(
    entry_id: &str,
    layer: MemoryLayer,
    project_id: Option<&str>,
    revision: u64,
    payload: &str,
) -> MemorySyncEnvelope {
    MemorySyncEnvelope {
        entry_id: entry_id.into(),
        layer,
        project_id: project_id.map(str::to_owned),
        device_id: "desktop-a".into(),
        revision,
        updated_at_ms: 1_765_000_000_000,
        content_sha256: content_digest(payload.as_bytes()),
        tombstone: false,
        payload: Some(payload.into()),
    }
}

#[test]
fn all_four_layers_follow_the_default_and_enabled_policy_matrix() {
    use MemoryLayer::{DeviceLocal, EphemeralSession, ProjectShared, UserGlobal};

    let default = MemorySharingPolicy::default();
    assert!(!default.allow_user_global_sync);
    assert!(default.allowed_project_ids.is_empty());
    assert!(!default.allow_device_local_sync());

    let enabled = enabled_policy();
    assert!(!enabled.allow_device_local_sync());
    for (layer, project_id, may_persist, may_sync) in [
        (UserGlobal, None, true, true),
        (ProjectShared, Some("team-a"), true, true),
        (DeviceLocal, None, true, false),
        (EphemeralSession, None, false, false),
    ] {
        assert!(!default.can_sync_outbound(layer, project_id), "{layer:?}");
        assert_eq!(
            MemorySharingPolicy::can_persist_local(layer),
            may_persist,
            "{layer:?}"
        );
        assert_eq!(enabled.can_sync_outbound(layer, project_id), may_sync);
    }

    for project_id in [Some("team-a"), Some("team-b"), None] {
        assert!(!enabled.can_sync_outbound(DeviceLocal, project_id));
        assert!(!enabled.can_sync_outbound(EphemeralSession, project_id));
    }
}

#[test]
fn project_authorization_is_exact_and_independent_of_user_global() {
    let mut policy = enabled_policy();
    for project_id in [
        None,
        Some(""),
        Some("team-b"),
        Some("Team-a"),
        Some(" team-a"),
    ] {
        assert!(!policy.can_sync_outbound(MemoryLayer::ProjectShared, project_id));
    }
    policy.allowed_project_ids.insert(" ".into());
    assert!(!policy.can_sync_outbound(MemoryLayer::ProjectShared, Some(" ")));
    assert!(!policy.can_sync_outbound(MemoryLayer::UserGlobal, Some("team-a")));
    policy.allow_user_global_sync = false;
    assert!(!policy.can_sync_outbound(MemoryLayer::UserGlobal, None));
    assert!(policy.can_sync_outbound(MemoryLayer::ProjectShared, Some("team-a")));
}

#[test]
fn outbound_batch_keeps_only_the_authorized_layers_and_projects() {
    use MemoryLayer::{DeviceLocal, EphemeralSession, ProjectShared, UserGlobal};

    let entries = [
        live_entry("global", UserGlobal, None, 2, "portable guidance"),
        live_entry(
            "shared",
            ProjectShared,
            Some("team-a"),
            3,
            "project guidance",
        ),
        live_entry(
            "foreign",
            ProjectShared,
            Some("team-b"),
            1,
            "private guidance",
        ),
        live_entry("unscoped", ProjectShared, None, 1, "no project ID"),
        live_entry("machine", DeviceLocal, None, 1, "device-only note"),
        live_entry("temporary", EphemeralSession, None, 1, "session-only note"),
    ];
    assert!(build_outbound_batch(&entries, &MemorySharingPolicy::default(), "mobile-b").is_empty());

    let outbound = build_outbound_batch(&entries, &enabled_policy(), "mobile-b");
    assert_eq!(outbound.len(), 2);
    for (actual, original) in outbound.iter().zip(&entries[..2]) {
        let expected = MemorySyncEnvelope {
            device_id: "mobile-b".into(),
            ..original.clone()
        };
        assert_eq!(actual, &expected);
        assert_eq!(original.device_id, "desktop-a");
    }
}

#[test]
fn outbound_batch_detects_absolute_paths_across_platforms() {
    let policy = enabled_policy();
    for payload in [
        "Read an arbitrary root like /private-work/notes.txt",
        "folder=/opt/local/cache",
        "打开：/home/kiana/notes.md。",
        "打开/home/kiana/notes.md。",
        "警告：/etc/passwd",
        "用户目录：/Users/kiana/notes.md",
        "打开 ~/notes.md",
        "Add -I/usr/local/include and -Lrelative/lib",
        "Use clang -isystem/opt/local/include",
        r"Use clang -IC:\Users\kiana\include",
        "Read the compiler response file @/private/flags.rsp",
        r"Read C:\Users\kiana\notes.md",
        r"Read 'D:/Private Notes/archive.txt'",
        r"Read \\host\share\notes.md",
        r"Read \Users\kiana\notes.md",
        "Read //host/share/notes.md",
        "Read file:///Users/kiana/notes.md",
        "The Unix root is `/`",
        r#"{"file":"C:\\Users\\kiana\\notes.md"}"#,
        "Open https://example.org/view?path=/private-work/notes.txt",
        "Open https://example.org/view?path=%2Fprivate-work%2Fnotes.txt",
    ] {
        for (layer, project_id) in [
            (MemoryLayer::UserGlobal, None),
            (MemoryLayer::ProjectShared, Some("team-a")),
        ] {
            let entry = live_entry("sensitive", layer, project_id, 1, payload);
            assert!(
                build_outbound_batch(&[entry], &policy, "mobile-b").is_empty(),
                "{layer:?} leaked {payload:?}"
            );
        }
    }

    for payload in [
        "Read docs/manual.md, ./docs/current.md or ../docs/legacy.md",
        "Read https://example.org/docs/manual.md",
        "Read https://[2001:db8::1]/docs/manual.md",
        "参见https://example.org/docs/manual.md。",
        "Add -Irelative/include",
        "Ratio 1/2 and Windows drive-relative path C:notes.md",
        "开发/测试环境以及复查 / 回滚流程",
        "执行 /compact，访问 /api/v1 和 /api/v1/report.json",
        "保留 // 注释与中英混合的 deploy/回滚步骤",
    ] {
        let entry = live_entry("portable", MemoryLayer::UserGlobal, None, 1, payload);
        let outbound = build_outbound_batch(&[entry], &policy, "mobile-b");
        assert_eq!(outbound.len(), 1, "{payload:?}");
        assert_eq!(outbound[0].payload.as_deref(), Some(payload));
    }
}

#[test]
fn outbound_batch_does_not_leak_paths_through_wire_metadata() {
    let mut policy = enabled_policy();
    policy.allowed_project_ids.insert("/private/project".into());
    let entries = [
        live_entry("/private/entry", MemoryLayer::UserGlobal, None, 1, "clean"),
        live_entry(
            "project-memory",
            MemoryLayer::ProjectShared,
            Some("/private/project"),
            1,
            "clean",
        ),
    ];
    assert!(build_outbound_batch(&entries, &policy, "mobile-b").is_empty());

    let clean = live_entry("clean-entry", MemoryLayer::UserGlobal, None, 1, "clean");
    assert!(build_outbound_batch(&[clean], &policy, r"C:\Devices\desktop-a").is_empty());
}

#[test]
fn merge_is_idempotent_and_applies_the_direct_successor_even_with_the_same_content() {
    let local = live_entry("note", MemoryLayer::UserGlobal, None, 8, "guidance");
    assert_eq!(
        merge_inbound_envelope(None, &local),
        SyncMergeOutcome::Applied(local.clone())
    );

    let duplicate = MemorySyncEnvelope {
        device_id: "mobile-b".into(),
        updated_at_ms: local.updated_at_ms + 500,
        ..local.clone()
    };
    assert_eq!(
        merge_inbound_envelope(Some(&local), &duplicate),
        SyncMergeOutcome::Unchanged
    );

    let next = MemorySyncEnvelope {
        revision: local.revision + 1,
        updated_at_ms: local.updated_at_ms - 500,
        ..duplicate
    };
    assert_eq!(
        merge_inbound_envelope(Some(&local), &next),
        SyncMergeOutcome::Applied(next.clone())
    );
    assert_eq!(
        merge_inbound_envelope(Some(&next), &next),
        SyncMergeOutcome::Unchanged
    );
}

#[test]
fn merge_reports_competing_stale_and_skipped_revisions() {
    let local = live_entry("note", MemoryLayer::UserGlobal, None, 4, "keep me");
    for revision in [3, 4, 6] {
        let incoming = live_entry("note", MemoryLayer::UserGlobal, None, revision, "edit");
        assert_eq!(
            merge_inbound_envelope(Some(&local), &incoming),
            SyncMergeOutcome::Conflict {
                local_rev: 4,
                incoming_rev: revision,
            }
        );
    }
    assert_eq!(local.revision, 4);
    assert_eq!(local.payload.as_deref(), Some("keep me"));
}

#[test]
fn merge_requires_the_same_entry_layer_and_project() {
    let local = live_entry("note", MemoryLayer::ProjectShared, Some("team-a"), 4, "old");
    for (entry_id, layer, project_id) in [
        ("other", MemoryLayer::ProjectShared, Some("team-a")),
        ("note", MemoryLayer::ProjectShared, Some("team-b")),
        ("note", MemoryLayer::UserGlobal, None),
    ] {
        let incoming = live_entry(entry_id, layer, project_id, 5, "new");
        assert_eq!(
            merge_inbound_envelope(Some(&local), &incoming),
            SyncMergeOutcome::Conflict {
                local_rev: 4,
                incoming_rev: 5,
            }
        );
    }
}

#[test]
fn inbound_merge_rejects_private_layers_and_malformed_content() {
    let live = live_entry("note", MemoryLayer::UserGlobal, None, 3, "guidance");
    let invalid = [
        MemorySyncEnvelope {
            layer: MemoryLayer::DeviceLocal,
            ..live.clone()
        },
        MemorySyncEnvelope {
            layer: MemoryLayer::EphemeralSession,
            ..live.clone()
        },
        MemorySyncEnvelope {
            project_id: Some("team-a".into()),
            ..live.clone()
        },
        MemorySyncEnvelope {
            layer: MemoryLayer::ProjectShared,
            ..live.clone()
        },
        MemorySyncEnvelope {
            revision: 0,
            ..live.clone()
        },
        MemorySyncEnvelope {
            payload: None,
            ..live.clone()
        },
        MemorySyncEnvelope {
            payload: Some("changed without updating the digest".into()),
            ..live.clone()
        },
        live_entry("note", MemoryLayer::UserGlobal, None, 3, "Read /private"),
        MemorySyncEnvelope {
            tombstone: true,
            ..live.clone()
        },
        MemorySyncEnvelope {
            content_sha256: "broken".into(),
            tombstone: true,
            payload: None,
            ..live.clone()
        },
    ];
    assert!(build_outbound_batch(&invalid, &enabled_policy(), "mobile-b").is_empty());
    for incoming in &invalid {
        assert_eq!(
            merge_inbound_envelope(None, incoming),
            SyncMergeOutcome::Rejected,
            "accepted {incoming:?}"
        );
    }
}

#[test]
fn tombstone_sync_keeps_its_revision_and_prevents_a_stale_restore() {
    let live = live_entry("note", MemoryLayer::ProjectShared, Some("team-a"), 6, "old");
    let tombstone = MemorySyncEnvelope {
        revision: 7,
        tombstone: true,
        payload: None,
        ..live.clone()
    };
    let outbound = build_outbound_batch(&[tombstone], &enabled_policy(), "mobile-b");
    assert_eq!(outbound.len(), 1);
    let deleted = &outbound[0];
    assert!(deleted.tombstone);
    assert_eq!(deleted.revision, 7);
    assert_eq!(deleted.payload, None);
    let encoded: Value = serde_json::from_str(&deleted.to_json()).unwrap();
    assert_eq!(encoded["tombstone"], true);
    assert!(encoded.as_object().unwrap().contains_key("payload"));
    assert!(encoded["payload"].is_null());
    assert_eq!(
        merge_inbound_envelope(None, deleted),
        SyncMergeOutcome::Applied(deleted.clone())
    );
    assert_eq!(
        merge_inbound_envelope(Some(&live), deleted),
        SyncMergeOutcome::Applied(deleted.clone())
    );
    assert_eq!(
        merge_inbound_envelope(Some(deleted), deleted),
        SyncMergeOutcome::Unchanged
    );
    assert_eq!(
        merge_inbound_envelope(Some(deleted), &live),
        SyncMergeOutcome::Conflict {
            local_rev: 7,
            incoming_rev: 6,
        }
    );

    let same_revision_live = MemorySyncEnvelope {
        revision: deleted.revision,
        ..live
    };
    assert_eq!(
        merge_inbound_envelope(Some(deleted), &same_revision_live),
        SyncMergeOutcome::Conflict {
            local_rev: 7,
            incoming_rev: 7,
        }
    );

    let recreate = live_entry("note", MemoryLayer::ProjectShared, Some("team-a"), 8, "new");
    assert_eq!(
        merge_inbound_envelope(Some(deleted), &recreate),
        SyncMergeOutcome::Applied(recreate.clone())
    );
}

#[test]
fn envelope_json_uses_canonical_escaping_and_preserves_all_fields() {
    let payload = "路径提示\n\"引文\"和反斜杠 \\ 以及控制字节 \u{1}";
    let entry = live_entry(
        "note",
        MemoryLayer::ProjectShared,
        Some("team-a"),
        6,
        payload,
    );
    let encoded = entry.to_json();
    let decoded: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(encoded, stringify(&decoded));
    assert!(encoded.contains(r#"路径提示\n\"引文\"和反斜杠 \\ 以及控制字节 \u0001"#));
    assert_eq!(decoded["entry_id"], "note");
    assert_eq!(decoded["layer"], "project_shared");
    assert_eq!(decoded["project_id"], "team-a");
    assert_eq!(decoded["device_id"], "desktop-a");
    assert_eq!(decoded["revision"], 6);
    assert_eq!(decoded["updated_at_ms"], entry.updated_at_ms);
    assert_eq!(decoded["content_sha256"], entry.content_sha256);
    assert_eq!(decoded["tombstone"], false);
    assert_eq!(decoded["payload"], payload);
}

#[test]
fn envelope_json_round_trips_full_width_versions_and_timestamps() {
    let mut entry = live_entry("note", MemoryLayer::UserGlobal, None, 1, "guidance");
    entry.updated_at_ms = u64::MAX;
    for (revision, wire_revision) in [
        (
            9_007_199_254_740_991,
            Value::from(9_007_199_254_740_991_u64),
        ),
        (9_007_199_254_740_992, Value::from("9007199254740992")),
        (9_007_199_254_740_993, Value::from("9007199254740993")),
        (u64::MAX, Value::from("18446744073709551615")),
    ] {
        entry.revision = revision;
        let encoded = entry.to_json();
        let value: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(value["revision"], wire_revision);
        assert_eq!(value["updated_at_ms"], "18446744073709551615");
        assert!(value.as_object().unwrap().contains_key("project_id"));
        assert!(value["project_id"].is_null());
        let decoded: MemorySyncEnvelope = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, entry);
        assert_eq!(decoded.to_json(), encoded);
    }

    let max_decimal = u64::MAX.to_string();
    let quoted = format!("\"{max_decimal}\"");
    let unsafe_number = entry.to_json().replacen(&quoted, &max_decimal, 1);
    assert!(serde_json::from_str::<MemorySyncEnvelope>(&unsafe_number).is_err());
    let first = live_entry("note", MemoryLayer::UserGlobal, None, 1, "new content");
    assert_eq!(
        merge_inbound_envelope(Some(&entry), &first),
        SyncMergeOutcome::Conflict {
            local_rev: u64::MAX,
            incoming_rev: 1,
        }
    );
}
