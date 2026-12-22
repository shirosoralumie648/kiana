use std::{
    collections::BTreeMap,
    fs,
    time::{Duration, UNIX_EPOCH},
};

use kiana_memory::{
    MEMORY_TTL_MS, MemoryConfig, MemoryEntry, MemoryEntryDraft, MemoryLayer, MemoryScope,
    MemoryService, MemoryStateAnchors, MemoryStore, MemoryType, MemoryVolatility, RecallConfig,
    RecallSession, ScopePaths, WriteBatch, WriteSource, check_state_anchors, content_digest,
};

const LEGACY_ENTRY: &str = concat!(
    "---\nid: release\nname: \"发布说明\"\ndescription: \"发布配置\"\n",
    "type: reference\nrevision: 3\nderived_from: [\"base\"]\nsource_key: \"session:4\"\n",
    "---\n发布前核对当前配置。"
);

#[test]
fn legacy_seven_fields_keep_canonical_bytes_and_static_defaults() {
    let entry = MemoryEntry::from_file_bytes(LEGACY_ENTRY.as_bytes()).unwrap();
    assert_eq!(entry.volatility, MemoryVolatility::Static);
    assert!(entry.state_anchors.is_none());
    assert!(entry.created_at_ms.is_none());
    assert!(entry.updated_at_ms.is_none());
    assert!(entry.valid_from_ms.is_none());
    assert!(entry.valid_until_ms.is_none());
    assert!(entry.superseded_by.is_none());
    assert_eq!(entry.to_file_bytes(), LEGACY_ENTRY.as_bytes());
}

#[test]
fn v2_fields_round_trip_and_validity_has_exclusive_end() {
    let mut entry = MemoryEntry::from_file_bytes(LEGACY_ENTRY.as_bytes()).unwrap();
    entry.created_at_ms = Some(75);
    entry.updated_at_ms = Some(80);
    entry.valid_from_ms = Some(100);
    entry.valid_until_ms = Some(200);
    entry.volatility = MemoryVolatility::Volatile;
    entry.state_anchors = Some(MemoryStateAnchors {
        git_head: Some("aBc123".into()),
        file_sha256s: BTreeMap::from([
            ("b/发布配置.toml".into(), "second".into()),
            ("a/config.toml".into(), "first".into()),
        ]),
        verify_tool: Some("read".into()),
    });
    assert!(!entry.is_active_at(99));
    assert!(entry.is_active_at(100));
    assert!(entry.is_active_at(199));
    assert!(!entry.is_active_at(200));
    entry.superseded_by = Some("replacement".into());
    assert!(!entry.is_active_at(150));

    let bytes = entry.to_file_bytes();
    let parsed = MemoryEntry::from_file_bytes(&bytes).unwrap();
    assert_eq!(parsed, entry);
    assert_eq!(parsed.to_file_bytes(), bytes);
}

#[test]
fn anchor_check_detects_head_digest_and_missing_observations_independently() {
    let mut entry = MemoryEntry::from_file_bytes(LEGACY_ENTRY.as_bytes()).unwrap();
    let file_shas = BTreeMap::from([("config.toml".into(), "aabbcc".into())]);
    assert!(!check_state_anchors(&entry, None, &BTreeMap::new()));
    entry.volatility = MemoryVolatility::Volatile;
    entry.state_anchors = Some(MemoryStateAnchors {
        git_head: Some("ABC123".into()),
        file_sha256s: file_shas.clone(),
        verify_tool: Some("read".into()),
    });
    assert!(!check_state_anchors(&entry, Some("abc123"), &file_shas));
    assert!(check_state_anchors(&entry, Some("def456"), &file_shas));
    assert!(check_state_anchors(&entry, None, &file_shas));
    assert!(check_state_anchors(
        &entry,
        Some("abc123"),
        &BTreeMap::new()
    ));
    assert!(check_state_anchors(
        &entry,
        Some("abc123"),
        &BTreeMap::from([("config.toml".into(), "new digest".into())])
    ));
}

#[tokio::test]
async fn recall_checks_disk_anchors_and_surfaces_stale_marker_and_flag() {
    let workspace = tempfile::tempdir().unwrap();
    let metadata = tempfile::tempdir().unwrap();
    let paths = ScopePaths::project_in(metadata.path(), workspace.path()).unwrap();
    let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    let mut entry = MemoryEntry::from_file_bytes(LEGACY_ENTRY.as_bytes()).unwrap();
    entry.volatility = MemoryVolatility::Volatile;
    entry.state_anchors = Some(MemoryStateAnchors {
        file_sha256s: BTreeMap::from([("config.toml".into(), content_digest(b"version = 1"))]),
        verify_tool: Some("read".into()),
        ..MemoryStateAnchors::default()
    });
    fs::write(paths.entry_path(&entry.id), entry.to_file_bytes()).unwrap();
    let path = workspace.path().join("config.toml");
    fs::write(&path, "version = 1").unwrap();

    let mut session = RecallSession::new();
    let config = RecallConfig::default();
    let fresh = session
        .recall(&store, "发布配置", None, &config)
        .await
        .unwrap();
    assert_eq!(fresh.selected.len(), 1);
    assert!(!fresh.selected[0].requires_reverification);
    assert!(!fresh.message.unwrap().content.contains("[STALE:"));

    fs::write(&path, "version = 2").unwrap();
    session.reset();
    let stale = session
        .recall(&store, "发布配置", None, &config)
        .await
        .unwrap();
    assert_eq!(stale.selected.len(), 1);
    assert!(stale.selected[0].requires_reverification);
    assert_eq!(stale.selected[0].verification_tool.as_deref(), Some("read"));
    assert!(
        stale
            .message
            .unwrap()
            .content
            .contains("[STALE: anchored state changed — re-verify via read]")
    );
}

#[test]
fn ordinary_replacement_preserves_metadata_and_advances_explicit_record_time() {
    let workspace = tempfile::tempdir().unwrap();
    let metadata = tempfile::tempdir().unwrap();
    let paths = ScopePaths::project_in(metadata.path(), workspace.path()).unwrap();
    let service =
        MemoryService::trusted(MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap());
    let mut entry = MemoryEntry::from_file_bytes(LEGACY_ENTRY.as_bytes()).unwrap();
    entry.created_at_ms = Some(10);
    entry.updated_at_ms = Some(20);
    entry.valid_from_ms = Some(30);
    entry.volatility = MemoryVolatility::Volatile;
    entry.state_anchors = Some(MemoryStateAnchors {
        git_head: Some("abc123".into()),
        ..MemoryStateAnchors::default()
    });
    fs::write(paths.entry_path(&entry.id), entry.to_file_bytes()).unwrap();

    let draft = MemoryEntryDraft::new("发布说明", "发布配置", MemoryType::Reference, "新内容");
    service
        .apply(
            WriteBatch::new().replace(&entry.id, draft),
            WriteSource::Tool,
        )
        .unwrap();
    let updated = service.store().read_entry(&entry.id).unwrap();
    assert_eq!(updated.body, "新内容");
    assert_eq!(updated.created_at_ms, entry.created_at_ms);
    assert!(updated.updated_at_ms > entry.updated_at_ms);
    assert_eq!(updated.valid_from_ms, entry.valid_from_ms);
    assert_eq!(updated.volatility, entry.volatility);
    assert_eq!(updated.state_anchors, entry.state_anchors);
}

#[tokio::test]
async fn ttl_archives_a_topic_until_explicit_revalidation() {
    let metadata = tempfile::tempdir().unwrap();
    let paths = ScopePaths::user_at(metadata.path());
    let service =
        MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap());
    let draft = MemoryEntryDraft::new(
        "Release preference",
        "Release manuals",
        MemoryType::User,
        "An outdated secret fact",
    );
    service
        .apply(WriteBatch::new().add(draft.clone()), WriteSource::User)
        .unwrap();
    let id = "release-preference";
    let created = service.store().read_entry(id).unwrap();
    let expires = created.last_verified_at_ms.unwrap() + MEMORY_TTL_MS;
    assert!(!created.is_stale_at(expires - 1, 0));
    assert!(created.is_stale_at(expires, 0));

    service
        .apply(WriteBatch::new().replace(id, draft), WriteSource::User)
        .unwrap();
    let edited = service.store().read_entry(id).unwrap();
    assert_eq!(edited.last_verified_at_ms, created.last_verified_at_ms);
    assert!(
        service
            .store()
            .load_snapshot_at(expires)
            .unwrap()
            .entries
            .is_empty()
    );

    let mut session = RecallSession::new();
    let at = UNIX_EPOCH + Duration::from_millis(expires);
    let mut report = session
        .recall_at(
            service.store(),
            "Release manuals",
            None,
            &RecallConfig::default(),
            at,
        )
        .await
        .unwrap();
    assert!(report.receipt().recalled[0].stale);
    let message = report.message.take().unwrap();
    assert!(message.content.contains("[STALE]"));
    assert!(!message.content.contains("outdated secret fact"));

    service.revalidate(id, expires).unwrap();
    let restored = service.store().read_entry(id).unwrap();
    assert_eq!(restored.last_verified_at_ms, Some(expires));
    assert_eq!(restored.revision, edited.revision + 1);
    assert_eq!(
        service.store().load_snapshot_at(expires).unwrap().entries[0].id,
        id
    );
}

#[test]
fn valid_hand_edit_recovers_missing_nonessential_fields() {
    let data =
        b"---\n# handwritten memory\n\nname: 'Dev''s note'\n\ntype: reference\n---\nRead this.";
    let entry = MemoryEntry::from_topic_bytes(data, "dev-note").unwrap();
    assert_eq!(entry.name, "Dev's note");
    assert_eq!(entry.description, "Dev's note");
    assert_eq!(entry.revision, 1);
    assert_eq!(
        MemoryEntry::from_file_bytes(&entry.to_file_bytes()).unwrap(),
        entry
    );
}

#[tokio::test]
async fn recall_receipt_deduplicates_each_layer_and_dismisses_for_one_turn() {
    let metadata = tempfile::tempdir().unwrap();
    let mut combined = kiana_memory::Manifest::default();
    for (scope, path, body) in [
        (MemoryScope::User, "user", "Remember the release scripts"),
        (
            MemoryScope::Project,
            "project",
            "Use the release scripts here",
        ),
    ] {
        let paths = ScopePaths::at_root(scope, metadata.path().join(path));
        let service =
            MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap());
        service
            .apply(
                WriteBatch::new().add(MemoryEntryDraft::new(
                    "Release",
                    "Release scripts",
                    MemoryType::Reference,
                    body,
                )),
                WriteSource::User,
            )
            .unwrap();
        combined
            .entries
            .extend(service.store().scan_manifest().unwrap().entries);
    }

    let mut session = RecallSession::new();
    session.dismiss_recalled("release");
    let config = RecallConfig::default();
    let report = session
        .recall_from_manifest(combined.clone(), "release scripts", None, &config)
        .await
        .unwrap();
    assert!(report.message.is_none());
    let report = session
        .recall_from_manifest(combined.clone(), "release scripts", None, &config)
        .await
        .unwrap();
    let receipt = session.receipt(&report);
    assert_eq!(receipt.recalled.len(), 2);
    assert!(
        receipt
            .dedup
            .contains(&(MemoryLayer::UserGlobal, "release".into()))
    );
    assert!(
        receipt
            .dedup
            .contains(&(MemoryLayer::ProjectShared, "release".into()))
    );
    let repeated = session
        .recall_from_manifest(combined, "release scripts", None, &config)
        .await
        .unwrap();
    assert!(repeated.message.is_none());
    assert_eq!(session.receipt(&repeated).dedup, receipt.dedup);
}

#[tokio::test]
async fn old_matching_titles_never_consume_the_only_live_slot() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
    let service =
        MemoryService::trusted(MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap());
    let old = MemoryEntryDraft::new(
        "email database release policy",
        "email database release policy",
        MemoryType::User,
        "old policy",
    );
    let live = MemoryEntryDraft::new("notice", "current", MemoryType::User, "email disabled");
    service
        .apply(WriteBatch::new().add(old).add(live), WriteSource::User)
        .unwrap();
    let mut old = service
        .store()
        .read_entry("email-database-release-policy")
        .unwrap();
    old.last_verified_at_ms = Some(1);
    old.ttl_started_at_ms = Some(1);
    fs::write(paths.entry_path(&old.id), old.to_file_bytes()).unwrap();
    let report = RecallSession::new()
        .recall(
            service.store(),
            "email database release policy",
            None,
            &RecallConfig {
                max_selected: 1,
                ..RecallConfig::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, "notice");
    assert!(report.message.unwrap().content.contains("email disabled"));
}
