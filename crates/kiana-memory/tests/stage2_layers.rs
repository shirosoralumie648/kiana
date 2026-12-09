use std::collections::BTreeSet;
use std::fs;
use std::time::Duration;

use kiana_memory::entry::{MemoryReference, MemoryReferenceLocator};
use kiana_memory::sync_engine::{
    ConflictResolution, InMemorySyncRelay, MemorySyncEngine, MemorySyncTransport, SyncAccess,
    SyncRuntimeMode, SyncScope, SyncWrite,
};
use kiana_memory::sync_layers::{
    ENV_CAPABILITY_CARD_TTL, EnvCapabilityCard, EnvCapabilityInput, EphemeralMemory, MemoryLayer,
    MemorySharingPolicy, MemorySyncEnvelope, RepoCapabilityInput,
};
use kiana_memory::{
    MemoryConfig, MemoryEntry, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore,
    MemoryType, ScopePaths, WriteBatch, WriteSource, content_digest,
};

#[test]
fn linked_worktrees_share_metadata_and_leave_checkout_unchanged() {
    let fixture = tempfile::tempdir().unwrap();
    let main = fixture.path().join("main");
    let linked = fixture.path().join("linked");
    let metadata = fixture.path().join("metadata");
    let dot_git = main.join(".git");
    let linked_git_dir = dot_git.join("worktrees").join("linked");
    fs::create_dir_all(dot_git.join("objects")).unwrap();
    fs::create_dir_all(dot_git.join("refs").join("heads")).unwrap();
    fs::create_dir_all(&linked_git_dir).unwrap();
    fs::create_dir(&linked).unwrap();
    fs::write(dot_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(linked_git_dir.join("HEAD"), "ref: refs/heads/linked\n").unwrap();
    fs::write(linked_git_dir.join("commondir"), "../..\n").unwrap();
    fs::write(
        linked_git_dir.join("gitdir"),
        format!("{}\n", linked.join(".git").display()),
    )
    .unwrap();
    fs::write(
        linked.join(".git"),
        format!("gitdir: {}\n", linked_git_dir.display()),
    )
    .unwrap();

    let main_paths = ScopePaths::project_in(&metadata, &main).unwrap();
    let linked_paths = ScopePaths::project_in(&metadata, &linked).unwrap();
    assert_eq!(main_paths.root, linked_paths.root);
    assert_ne!(main_paths.workspace(), linked_paths.workspace());
    assert_eq!(main_paths.repo_fingerprint(), None);
    assert_eq!(
        main_paths.reference_fingerprint(),
        linked_paths.reference_fingerprint()
    );
    assert!(main_paths.is_same_repository(&linked));
    assert!(ScopePaths::project_in(&main, &linked).is_err());

    let main_default = ScopePaths::project_at(&main);
    let linked_default = ScopePaths::project_at(&linked);
    assert_eq!(main_default.root, linked_default.root);
    assert!(!main_default.root.starts_with(&main));
    assert!(!linked_default.root.starts_with(&linked));

    let first =
        MemoryService::trusted(MemoryStore::open(main_paths, MemoryConfig::default()).unwrap());
    first
        .apply(WriteBatch::new().add(draft()), WriteSource::User)
        .unwrap();
    let second = MemoryStore::open(linked_paths, MemoryConfig::default()).unwrap();
    assert_eq!(second.list_entries().unwrap().len(), 1);
    assert!(!main.join(".kiana").exists());
    assert!(!linked.join(".kiana").exists());
}

#[cfg(unix)]
#[test]
fn bound_namespaces_reject_symlinks_and_retain_explicit_legacy_lookup() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let metadata = temp.path().join("metadata");
    fs::create_dir(&workspace).unwrap();
    let legacy = ScopePaths::legacy_project_at(&workspace);
    let service =
        MemoryService::trusted(MemoryStore::open(legacy, MemoryConfig::default()).unwrap());
    service
        .apply(WriteBatch::new().add(draft()), WriteSource::User)
        .unwrap();
    let external = ScopePaths::project_in(&metadata, &workspace).unwrap();
    let store = MemoryStore::open(external.clone(), MemoryConfig::default()).unwrap();
    assert!(store.list_entries().unwrap().is_empty());
    fs::remove_dir(&external.topics_dir).unwrap();
    std::os::unix::fs::symlink(&service.store().paths().topics_dir, &external.topics_dir).unwrap();
    assert!(MemoryStore::open(external, MemoryConfig::default()).is_err());
    assert_eq!(service.store().list_entries().unwrap().len(), 1);
}

#[test]
fn account_and_device_bindings_isolate_disk_and_transport() {
    let temp = tempfile::tempdir().unwrap();
    let user_a = ScopePaths::user_for(temp.path(), "account-a").unwrap();
    let user_b = ScopePaths::user_for(temp.path(), "account-b").unwrap();
    let device_a = ScopePaths::device_for(temp.path(), "device-a").unwrap();
    let device_b = ScopePaths::device_for(temp.path(), "device-b").unwrap();
    assert_ne!(user_a.root, user_b.root);
    assert_ne!(device_a.root, device_b.root);
    assert_eq!(device_a.device_id(), Some("device-a"));
    let account =
        MemoryService::trusted(MemoryStore::open(user_a, MemoryConfig::default()).unwrap());
    account
        .apply(WriteBatch::new().add(draft()), WriteSource::User)
        .unwrap();
    let device =
        MemoryService::trusted(MemoryStore::open(device_a, MemoryConfig::default()).unwrap());
    device
        .apply(WriteBatch::new().add(draft()), WriteSource::User)
        .unwrap();
    assert_eq!(device.store().layer(), MemoryLayer::DeviceLocal);
    assert!(
        MemoryStore::open(
            ScopePaths::at_root(MemoryScope::User, &device.store().paths().root),
            MemoryConfig::default(),
        )
        .is_err()
    );
    let mut engine = authenticated_engine(SyncScope::Account, None);
    let mut other_user = InMemorySyncRelay::for_user("account-b").unwrap();
    assert!(
        engine
            .sync_once(
                &mut other_user,
                Some(&account),
                ConflictResolution::KeepLocal
            )
            .is_err()
    );
    let mut same_user = InMemorySyncRelay::for_user("account-a").unwrap();
    assert!(
        engine
            .sync_once(&mut same_user, Some(&device), ConflictResolution::KeepLocal)
            .is_err()
    );
    assert_eq!(
        engine
            .sync_once(
                &mut same_user,
                Some(&account),
                ConflictResolution::KeepLocal
            )
            .unwrap()
            .pushed,
        1
    );
    for private in [MemoryLayer::DeviceLocal, MemoryLayer::EphemeralSession] {
        let envelope = make_envelope(private, None, false);
        let mut tombstone = envelope.clone();
        tombstone.tombstone = true;
        tombstone.payload = None;
        assert!(
            engine
                .plan_outbound(&[envelope.clone(), tombstone.clone()])
                .is_empty()
        );
        assert!(engine.cloud_entry_json(&envelope, None).is_err());
        assert!(
            same_user
                .push_envelope(SyncWrite {
                    expected_revision: 0,
                    envelope: tombstone,
                })
                .is_err()
        );
    }
}

#[test]
fn authenticated_cloud_entries_pin_repository_references() {
    let fingerprint = format!("sha256:{}", content_digest(b"repo"));
    let engine = authenticated_engine(SyncScope::Project(fingerprint.clone()), Some(&fingerprint));
    let not_verified = make_envelope(MemoryLayer::ProjectShared, Some(&fingerprint), false);
    assert!(
        engine
            .plan_outbound(std::slice::from_ref(&not_verified))
            .is_empty()
    );
    let verified = make_envelope(MemoryLayer::ProjectShared, Some(&fingerprint), true);
    let json = engine
        .cloud_entry_json(&verified, Some("cloud-project"))
        .unwrap();
    let fields: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(fields["layer"], "ProjectShared");
    assert_eq!(fields["user_id"], "account-a");
    assert_eq!(fields["projectId"], "cloud-project");
    assert_eq!(fields["repo_fingerprint"], fingerprint);
    assert_eq!(fields["code_references"][0]["file_path"], "src/lib.rs");
    assert_eq!(fields["code_references"][0]["symbol"], "api");
    assert!(fields.get("device_id").is_none());
    assert!(
        engine
            .cloud_entry_json(&verified, Some("/private/repo"))
            .is_err()
    );
}

#[test]
fn ephemeral_memory_expires_and_capability_card_only_contains_safe_observations() {
    let mut ephemeral =
        EphemeralMemory::new(Duration::from_secs(30), MemoryConfig::default()).unwrap();
    assert_eq!(ephemeral.layer(), MemoryLayer::EphemeralSession);
    let id = ephemeral.remember(draft()).unwrap();
    assert_eq!(ephemeral.search("preference")[0].id, id);
    ephemeral.close();
    assert!(ephemeral.search("").is_empty());
    assert!(ephemeral.remember(draft()).is_err());
    let mut expired = EphemeralMemory::new(Duration::ZERO, MemoryConfig::default()).unwrap();
    assert!(expired.remember(draft()).is_err());

    let temp = tempfile::tempdir().unwrap();
    let device = ScopePaths::device_for(temp.path(), "device-a").unwrap();
    let fingerprint = format!("sha256:{}", content_digest(b"repo"));
    let repos = [
        RepoCapabilityInput {
            repo_fingerprint: &fingerprint,
            branch: "feature/中文",
            dirty: true,
        },
        RepoCapabilityInput {
            repo_fingerprint: &fingerprint,
            branch: "feature/ghp_abcdefghijklmno",
            dirty: false,
        },
        RepoCapabilityInput {
            repo_fingerprint: "private-repo",
            branch: "main",
            dirty: false,
        },
    ];
    let card = EnvCapabilityCard::project(
        &device,
        EnvCapabilityInput {
            label: "/home/name",
            os: "Linux",
            arch: "x86_64",
            has_gpu: true,
            gpu_class: Some("192.168.1.2"),
            has_docker: true,
            repos: &repos,
            p2p_capable: false,
            online: true,
            last_seen_ms: 200,
        },
        &BTreeSet::from([fingerprint.clone()]),
    )
    .unwrap();
    let json = card.to_json_at(201).unwrap();
    let fields: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(fields["label"], "Kiana device");
    assert!(fields.get("gpu_class").is_none());
    assert_eq!(fields["repos"].as_array().unwrap().len(), 1);
    assert_eq!(fields["repos"][0]["branch"], "feature/中文");
    assert!(!json.contains("/home/name"));
    assert!(!json.contains("192.168.1.2"));
    assert!(card.to_json_at(199).is_err());
    assert!(
        card.to_json_at(200 + ENV_CAPABILITY_CARD_TTL.as_secs() * 1_000)
            .is_err()
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

fn draft() -> MemoryEntryDraft {
    MemoryEntryDraft::new(
        "Preference",
        "Reusable guidance",
        MemoryType::User,
        "Use short examples",
    )
}

fn authenticated_engine(scope: SyncScope, fingerprint: Option<&str>) -> MemorySyncEngine {
    MemorySyncEngine::new_authenticated(
        scope,
        MemorySharingPolicy {
            allow_user_global_sync: true,
            allowed_project_ids: fingerprint.into_iter().map(str::to_owned).collect(),
        },
        "account-a",
        "device-a",
        SyncRuntimeMode::Online,
        SyncAccess::ReadWrite,
    )
    .unwrap()
}

fn make_envelope(
    layer: MemoryLayer,
    fingerprint: Option<&str>,
    with_citation: bool,
) -> MemorySyncEnvelope {
    let mut entry = MemoryEntry::from_draft(draft(), "preference".into(), 1);
    if with_citation {
        entry.repo_fingerprint = fingerprint.map(str::to_owned);
        entry.references.push(MemoryReference {
            anchor_version: 1,
            file_path: "src/lib.rs".into(),
            commit_sha: "1".repeat(40),
            symbol_or_line_hash: MemoryReferenceLocator::Symbol {
                name: "api".into(),
                line_hash: "2".repeat(64),
            },
        });
    }
    let payload = String::from_utf8(entry.to_file_bytes()).unwrap();
    MemorySyncEnvelope {
        entry_id: entry.id,
        layer,
        project_id: fingerprint.map(str::to_owned),
        device_id: "device-a".into(),
        revision: 1,
        updated_at_ms: 20,
        content_sha256: content_digest(payload.as_bytes()),
        tombstone: false,
        payload: Some(payload),
    }
}
