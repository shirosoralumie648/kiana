//! Local-only literal inspection: all fixtures live under tempfile roots.
use crate::common;

use std::fs;
use std::path::Path;

use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryService, MemoryStore, MemoryType, ScopePaths, WriteBatch,
    WriteSource,
};
use kiana_session::memory_admin::literal_search::MemoryLiteralResults;
use kiana_session::memory_admin::{MemoryAdmin, MemoryAdminError, MemoryScope};
use kiana_session::memory_config::{MemoryResolution, MemoryWritePolicy};
use kiana_session::memory_wiring::MemoryWiringOptions;

fn admin(root: &Path) -> MemoryAdmin {
    MemoryAdmin::from_resolution(
        MemoryResolution {
            enabled: false,
            options: MemoryWiringOptions {
                root: Some(root.join("project")),
                user_root: Some(root.join("personal")),
                ..Default::default()
            },
            config: MemoryConfig::default(),
            writes: MemoryWritePolicy::default(),
            diagnostics: Vec::new(),
        },
        root.to_string_lossy().into_owned(),
        None,
    )
}

fn paths(root: &Path, scope: MemoryScope) -> ScopePaths {
    ScopePaths::at_root(
        scope,
        root.join(match scope {
            MemoryScope::Project => "project",
            MemoryScope::User => "personal",
        }),
    )
}

fn seed(paths: ScopePaths, name: &str, body: &str, parent: Option<&str>) {
    let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
    let mut draft = MemoryEntryDraft::new(
        name,
        "synthetic literal description",
        MemoryType::User,
        body,
    );
    if let Some(parent) = parent {
        draft.derived_from.push(parent.into());
    }
    MemoryService::trusted(store)
        .apply(WriteBatch::new().add(draft), WriteSource::User)
        .unwrap();
}

fn matches(
    result: MemoryLiteralResults,
) -> Vec<kiana_session::memory_admin::literal_search::MemoryLiteralMatch> {
    match result {
        MemoryLiteralResults::Matches(entries) => entries,
        MemoryLiteralResults::Uninitialized => panic!("expected initialized scope"),
    }
}

#[test]
fn absent_is_distinct_and_does_not_create_any_files() {
    let temp = tempfile::tempdir().unwrap();
    let admin = admin(temp.path());
    assert_eq!(
        admin.search_literal(MemoryScope::Project, "term").unwrap(),
        MemoryLiteralResults::Uninitialized
    );
    assert!(admin.search_literal(MemoryScope::Project, "").is_err());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn one_scope_literal_title_body_id_and_derived_entries() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    seed(
        paths(root, MemoryScope::Project),
        "shared",
        "项目事实",
        None,
    );
    seed(
        paths(root, MemoryScope::Project),
        "child",
        "项目事实",
        Some("shared"),
    );
    seed(
        paths(root, MemoryScope::User),
        "shared",
        "个人不同内容",
        None,
    );
    let admin = admin(root);
    let found = matches(
        admin
            .search_literal(MemoryScope::Project, "项目事实")
            .unwrap(),
    );
    assert_eq!(
        found.iter().map(|hit| hit.id.as_str()).collect::<Vec<_>>(),
        ["child", "shared"]
    );
    assert!(found.iter().all(|hit| hit.scope == MemoryScope::Project));
    assert_eq!(
        matches(admin.search_literal(MemoryScope::User, "项目事实").unwrap()).len(),
        0
    );
    assert_eq!(
        matches(
            admin
                .search_literal(MemoryScope::Project, "shared")
                .unwrap()
        )
        .len(),
        1
    );
    assert_eq!(
        matches(
            admin
                .search_literal(MemoryScope::Project, "SHARED")
                .unwrap()
        )
        .len(),
        0
    );
    assert_eq!(
        matches(
            admin
                .search_literal(MemoryScope::Project, "literal description")
                .unwrap()
        )
        .len(),
        2
    );
    assert_eq!(
        admin.load_literal_match(&found[0]).unwrap().body,
        "项目事实"
    );
}

#[test]
fn modified_or_recreated_version_cannot_be_opened_from_stale_result() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = paths(root, MemoryScope::Project);
    seed(project.clone(), "shared", "original", None);
    let admin = admin(root);
    let hit = matches(
        admin
            .search_literal(MemoryScope::Project, "original")
            .unwrap(),
    )
    .remove(0);
    let store = MemoryStore::open_existing(project.clone(), MemoryConfig::default())
        .unwrap()
        .unwrap();
    let mut entry = store.read_entry(&hit.id).unwrap();
    // Simulate replacement/recreation with the same revision: the full digest
    // still detects changed content.
    entry.body = "changed".into();
    fs::write(project.entry_path(&hit.id), entry.to_file_bytes()).unwrap();
    assert_eq!(
        admin.load_literal_match(&hit).unwrap_err(),
        MemoryAdminError::PinnedEntryChanged
    );
}

#[test]
fn invalid_topics_is_a_read_error_and_search_leaves_files_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = paths(root, MemoryScope::Project);
    fs::create_dir_all(&project.root).unwrap();
    fs::write(&project.topics_dir, b"not a directory").unwrap();
    let admin = admin(root);
    assert!(
        admin
            .search_literal(MemoryScope::Project, "needle")
            .is_err()
    );
    assert_eq!(fs::read(&project.topics_dir).unwrap(), b"not a directory");
    assert_eq!(fs::read_dir(&project.root).unwrap().count(), 1);
    assert!(!paths(root, MemoryScope::User).root.exists());
}

#[cfg(unix)]
#[test]
fn topics_symlink_does_not_read_another_scope() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let user = paths(root, MemoryScope::User);
    seed(user.clone(), "secret", "personal", None);
    let project = paths(root, MemoryScope::Project);
    fs::create_dir_all(&project.root).unwrap();
    symlink(&user.topics_dir, &project.topics_dir).unwrap();
    assert!(
        admin(root)
            .search_literal(MemoryScope::Project, "personal")
            .is_err()
    );
}

#[test]
fn project_search_does_not_read_a_corrupt_personal_entry() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = paths(root, MemoryScope::Project);
    let user = paths(root, MemoryScope::User);
    seed(project.clone(), "project-rule", "needle", None);
    seed(user.clone(), "personal-rule", "sensitive", None);
    let user_path = user.entry_path("personal-rule");
    fs::write(&user_path, b"corrupt").unwrap();
    let before = fs::read(&project.entry_path("project-rule")).unwrap();
    let admin = admin(root);
    assert_eq!(
        matches(
            admin
                .search_literal(MemoryScope::Project, "needle")
                .unwrap()
        )
        .len(),
        1
    );
    assert!(admin.search_literal(MemoryScope::User, "needle").is_err());
    assert_eq!(
        fs::read(&project.entry_path("project-rule")).unwrap(),
        before
    );
    assert_eq!(fs::read(user_path).unwrap(), b"corrupt");
}

#[tokio::test]
async fn reviewed_delete_rechecks_permission_version_and_only_cascades_in_selected_scope() {
    use common::{HarnessOptions, create_harness, run};
    use kiana_policy::PermissionMode;
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let project = paths(root, MemoryScope::Project);
        let user = paths(root, MemoryScope::User);
        seed(project.clone(), "shared", "old fact", None);
        seed(project.clone(), "copy", "old fact", Some("shared"));
        seed(user.clone(), "shared", "different fact", None);
        let harness = create_harness(HarnessOptions {
            memory: Some(MemoryWiringOptions {
                enabled: true,
                auto_extract: false,
                user_scope: true,
                root: Some(project.root.clone()),
                user_root: Some(user.root.clone()),
                session_dir: None,
            }),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let search = |text| {
            matches(
                session
                    .memory_admin()
                    .search_literal(MemoryScope::Project, text)
                    .unwrap(),
            )
            .remove(0)
        };
        let hit = search("shared");
        assert_eq!(hit.id, "shared");
        session.set_permission_mode(PermissionMode::ReadOnly);
        assert!(session.forget_confirmed_memory(&hit).is_err());
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let store = MemoryStore::open_existing(project.clone(), MemoryConfig::default())
            .unwrap()
            .unwrap();
        let mut current = store.read_entry("shared").unwrap();
        current.body = "new fact".into();
        fs::write(project.entry_path("shared"), current.to_file_bytes()).unwrap();
        assert_eq!(
            session.forget_confirmed_memory(&hit).unwrap_err(),
            MemoryAdminError::PinnedEntryChanged
        );
        // A changed entry is protected even if the edit landed after UI review.
        assert!(matches!(
            MemoryService::trusted(store).forget_if_unchanged(
                "shared",
                &hit.version.entry_digest,
                "test",
                1,
                WriteSource::Approval,
            ),
            Err(kiana_memory::MemoryError::PinnedEntryChanged { .. })
        ));
        let fresh = search("new fact");
        assert_eq!(session.forget_confirmed_memory(&fresh).unwrap(), 2);
        assert!(!project.entry_path("shared").exists());
        assert!(!project.entry_path("copy").exists());
        assert!(user.entry_path("shared").exists());
        assert!(
            !fs::read_to_string(&project.audit_path)
                .unwrap()
                .contains("new fact")
        );
        let matches = matches(
            session
                .memory_admin()
                .search_literal(MemoryScope::User, "different")
                .unwrap(),
        );
        assert_eq!(matches.len(), 1);
        assert!(harness.events_of_type("message_start").is_empty());
    })
    .await;
}

#[cfg(unix)]
#[test]
fn symlink_retarget_after_search_cannot_reveal_another_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let p = paths(root, MemoryScope::Project);
    let u = paths(root, MemoryScope::User);
    seed(p.clone(), "shared", "visible", None);
    seed(u.clone(), "shared", "private", None);
    let admin = admin(root);
    let hit = matches(
        admin
            .search_literal(MemoryScope::Project, "visible")
            .unwrap(),
    )
    .remove(0);
    fs::rename(&p.topics_dir, root.join("original")).unwrap();
    std::os::unix::fs::symlink(&u.topics_dir, &p.topics_dir).unwrap();
    assert!(matches!(
        admin.load_literal_match(&hit),
        Err(MemoryAdminError::Io(_))
    ));
}
