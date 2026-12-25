use crate::common;

use std::{fs, path::Path, process::Command, time::Duration};

use common::{HarnessOptions, create_harness, run};
use kiana_config::settings::schema::{MemoryScopesSettings, MemorySettings, Settings};
use kiana_memory::sync_engine::{
    ConflictResolution, InMemorySyncRelay, MemorySyncTransport, SyncAccess, SyncRuntimeMode,
    SyncScope,
};
use kiana_memory::sync_layers::{EphemeralMemory, MemoryLayer, MemorySharingPolicy};
use kiana_memory::{
    MEMORY_TTL_MS, MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore,
    MemoryType, MemoryWriteMetadata, ReferenceRequest, ReferenceTarget, RememberOptions,
    RememberOutcome, ScopePaths, WriteBatch, WriteSource, now_millis,
};
use kiana_policy::PermissionMode;
use kiana_session::memory_dream::{DreamCounts, DreamError, DreamLayerState, MEMORY_LAYERS};

fn draft(name: &str, body: &str) -> MemoryEntryDraft {
    MemoryEntryDraft::new(name, "Reusable guidance", MemoryType::User, body)
}

fn open(paths: ScopePaths) -> MemoryService {
    MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap())
}

fn seed(service: &MemoryService, entries: &[(&str, &str)]) -> Vec<String> {
    let batch = entries
        .iter()
        .fold(WriteBatch::new(), |batch, (name, body)| {
            batch.add(draft(name, body))
        });
    service
        .apply(batch, WriteSource::User)
        .unwrap()
        .applied
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

fn settings(
    project: &ScopePaths,
    user: &ScopePaths,
    enabled: bool,
    user_enabled: bool,
) -> Settings {
    Settings {
        memory: Some(MemorySettings {
            enabled: Some(enabled),
            root: Some(project.root.to_string_lossy().into_owned()),
            user_root: Some(user.root.to_string_lossy().into_owned()),
            scopes: Some(MemoryScopesSettings {
                user: Some(user_enabled),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn dream_prunes_and_merges_in_the_configured_store_and_refreshes_recall() {
    run(async {
        let roots = tempfile::tempdir().unwrap();
        let project = ScopePaths::at_root(MemoryScope::Project, roots.path().join("project"));
        let user = ScopePaths::user_at(roots.path());
        let store = open(project.clone());
        let ids = seed(
            &store,
            &[
                ("Alpha", "Check build."),
                ("Beta", "Check build."),
                ("Expired", "Retired guidance."),
            ],
        );
        let mut expired = store.store().read_entry(&ids[2]).unwrap();
        expired.last_verified_at_ms = Some(now_millis().saturating_sub(MEMORY_TTL_MS));
        fs::write(project.entry_path(&ids[2]), expired.to_file_bytes()).unwrap();
        let user_store = open(user.clone());
        seed(
            &user_store,
            &[
                ("User note", "Check build."),
                ("User duplicate", "Check build."),
            ],
        );
        let user_index = fs::read(&user.index_path).unwrap();
        let harness = create_harness(HarnessOptions {
            settings: Some(settings(&project, &user, true, false)),
            ..Default::default()
        })
        .await;
        let user_only = MemorySharingPolicy {
            allow_user_global_sync: true,
            ..Default::default()
        };
        assert!(
            harness
                .session
                .memory_sync_boundary(user_only, SyncRuntimeMode::Online)
                .outbound_scope(MemoryLayer::UserGlobal)
                .is_none()
        );
        let before = harness.session.memory_prompt_index().unwrap();
        assert!(before.contains(&ids[0]) && before.contains(&ids[1]));
        harness
            .session
            .set_permission_mode(PermissionMode::ReadOnly);
        assert!(matches!(
            harness.session.run_dream().await,
            Err(DreamError::ReadOnly)
        ));
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        let summary = harness.session.run_dream().await.unwrap();
        assert_eq!(
            summary.counts,
            DreamCounts {
                pruned: 1,
                merged: 1,
                promoted: 0
            }
        );
        assert_eq!(
            summary.layers.each_ref().map(|result| result.layer),
            MEMORY_LAYERS
        );
        assert!(matches!(
            summary.layers[0].state,
            DreamLayerState::Unavailable
        ));
        assert!(matches!(
            summary.layers[1].state,
            DreamLayerState::Consolidated {
                pruned: 1,
                merged: 1,
                conflicts: 0
            }
        ));
        assert!(matches!(
            summary.layers[2].state,
            DreamLayerState::DeviceOnly
        ));
        assert!(matches!(
            summary.layers[3].state,
            DreamLayerState::SessionOnly
        ));
        assert_eq!(fs::read(&user.index_path).unwrap(), user_index);
        let index = fs::read_to_string(&project.index_path).unwrap();
        assert!(!index.contains(&ids[2]));
        assert!(project.entry_path(&ids[2]).is_file());
        let refreshed = harness.session.memory_prompt_index().unwrap();
        assert_ne!(refreshed.contains(&ids[0]), refreshed.contains(&ids[1]));
        assert_eq!(
            harness.session.run_dream().await.unwrap().counts,
            DreamCounts::default()
        );
    })
    .await;
}

fn git(workspace: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(workspace)
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{args:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn git_workspace() -> tempfile::TempDir {
    let workspace = tempfile::tempdir().unwrap();
    git(workspace.path(), &["init", "--quiet"]);
    fs::write(workspace.path().join("build.txt"), "Check build output.\n").unwrap();
    git(workspace.path(), &["add", "build.txt"]);
    let tree = git(workspace.path(), &["write-tree"]);
    let head = git(
        workspace.path(),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            &tree,
            "-m",
            "test",
        ],
    );
    git(workspace.path(), &["update-ref", "HEAD", &head]);
    git(
        workspace.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://example.test/kiana/memory-fixture.git",
        ],
    );
    workspace
}

fn seed_cited_project_note(service: &MemoryService) {
    let outcome = service
        .remember_with(
            draft("Cited project note", "Check build output."),
            RememberOptions {
                metadata: MemoryWriteMetadata {
                    references: vec![ReferenceRequest {
                        file_path: "build.txt".into(),
                        target: ReferenceTarget::Line(1),
                    }],
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap();
    assert!(matches!(outcome, RememberOutcome::Committed(_)));
}

#[tokio::test]
async fn authenticated_sync_only_accepts_enabled_bound_shared_layers() {
    run(async {
        const USER: &str = "test-account";
        const DEVICE: &str = "test-device";
        let workspace = git_workspace();
        let roots = tempfile::tempdir().unwrap();
        let local_project = ScopePaths::at_root(MemoryScope::Project, roots.path().join("local"));
        let local_user = ScopePaths::user_at(roots.path());
        let account = open(ScopePaths::user_for(roots.path(), USER).unwrap());
        let project_paths = ScopePaths::project_for(roots.path(), workspace.path(), USER).unwrap();
        let fingerprint = project_paths.repo_fingerprint().unwrap().to_owned();
        let project = open(project_paths);
        let device = open(ScopePaths::device_for(roots.path(), DEVICE).unwrap());
        seed(&account, &[("Account note", "Account text.")]);
        seed(
            &project,
            &[("Uncited project note", "Private project text.")],
        );
        seed_cited_project_note(&project);
        seed(&device, &[("Device note", "Device text.")]);
        let mut ephemeral =
            EphemeralMemory::new(Duration::from_secs(30), MemoryConfig::default()).unwrap();
        ephemeral
            .remember(draft("Ephemeral note", "Ephemeral text."))
            .unwrap();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings: Some(settings(&local_project, &local_user, true, true)),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let policy = MemorySharingPolicy {
            allow_user_global_sync: true,
            allowed_project_ids: [fingerprint.clone()].into(),
        };
        let mode = SyncRuntimeMode::Online;
        let wrong_project = MemorySharingPolicy {
            allowed_project_ids: [format!("sha256:{}", "2".repeat(64))].into(),
            ..Default::default()
        };
        for blocked in [
            session.memory_sync_boundary(MemorySharingPolicy::default(), mode),
            session.memory_sync_boundary(wrong_project, mode),
            session.memory_sync_boundary(policy.clone(), SyncRuntimeMode::Offline),
            session.memory_sync_boundary(policy.clone(), SyncRuntimeMode::EphemeralReadOnly),
        ] {
            assert!(
                MEMORY_LAYERS
                    .iter()
                    .all(|layer| blocked.outbound_scope(*layer).is_none())
            );
        }
        let boundary = session.memory_sync_boundary(policy.clone(), mode);
        let mut relay = InMemorySyncRelay::for_user(USER).unwrap();
        for (layer, service, scope) in [
            (MemoryLayer::UserGlobal, &account, SyncScope::Account),
            (
                MemoryLayer::ProjectShared,
                &project,
                SyncScope::Project(fingerprint),
            ),
        ] {
            assert_eq!(boundary.outbound_scope(layer), Some(scope.clone()));
            let mut engine = boundary
                .open_engine(layer, USER, DEVICE, SyncAccess::ReadWrite)
                .unwrap()
                .unwrap();
            assert!(
                engine
                    .sync_once(&mut relay, Some(&device), ConflictResolution::KeepLocal)
                    .is_err()
            );
            assert_eq!(
                engine
                    .sync_once(&mut relay, Some(service), ConflictResolution::KeepLocal)
                    .unwrap()
                    .pushed,
                1
            );
            let updates = relay.fetch_envelopes(&scope, 0).unwrap();
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].envelope.layer, layer);
            if layer == MemoryLayer::ProjectShared {
                assert_eq!(updates[0].envelope.entry_id, "cited-project-note");
            }
        }
        for private in [MemoryLayer::DeviceLocal, MemoryLayer::EphemeralSession] {
            assert!(
                boundary
                    .open_engine(private, USER, DEVICE, SyncAccess::ReadWrite)
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(ephemeral.search("Ephemeral text.").len(), 1);
        let disabled = create_harness(HarnessOptions {
            settings: Some(settings(&local_project, &local_user, false, true)),
            ..Default::default()
        })
        .await;
        assert!(matches!(
            disabled.session.run_dream().await,
            Err(DreamError::Disabled)
        ));
        let blocked = disabled.session.memory_sync_boundary(policy, mode);
        assert!(
            MEMORY_LAYERS
                .iter()
                .all(|layer| blocked.outbound_scope(*layer).is_none())
        );
    })
    .await;
}
