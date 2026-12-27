//! WP11-S5 管理面验收。

use crate::common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::{HarnessOptions, create_harness, run, settings_from_json};
use kiana_memory::{
    ExtractionOutcome, ExtractionStatus, MemoryConfig, MemoryEntryDraft, MemoryService,
    MemoryStore, MemoryType, ScopePaths, WriteBatch, WriteSource,
};
use kiana_session::MemoryScope::{Project, User};
use kiana_session::memory_admin::{
    MemoryAdmin, MemoryAdminError, format_audit, format_list, format_rebuild, format_show,
    format_status,
};
use kiana_session::memory_config::{MemoryResolution, MemoryWritePolicy};
use kiana_session::memory_wiring::MemoryWiringOptions;
use serde_json::json;

const ID: &str = "deploy-rule";
const BODY: &str = "Never deploy on Fridays.";

fn resolution(workspace: &Path) -> MemoryResolution {
    MemoryResolution {
        enabled: false,
        options: MemoryWiringOptions {
            user_root: Some(workspace.join("home/.kiana/memory")),
            ..Default::default()
        },
        config: MemoryConfig::default(),
        writes: MemoryWritePolicy::default(),
        diagnostics: Vec::new(),
    }
}

fn admin(workspace: &Path) -> MemoryAdmin {
    MemoryAdmin::from_resolution(resolution(workspace), workspace.to_str().unwrap(), None)
}

fn seed(paths: &ScopePaths, name: &str) {
    let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    MemoryService::trusted(store)
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                name,
                "Deploy guidance",
                MemoryType::User,
                BODY,
            )),
            WriteSource::Tool,
        )
        .unwrap();
}

#[test]
fn status_and_reads_leave_uninitialized_scopes_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = ScopePaths::project_at(root);
    let user = ScopePaths::user_at(root.join("home"));
    let mut resolution = resolution(root);
    resolution.diagnostics.push("test warning".into());
    let admin = MemoryAdmin::from_resolution(resolution, root.to_str().unwrap(), None);

    let status = admin.status().unwrap();
    assert!(!status.enabled);
    assert_eq!(status.scopes.len(), 2);
    for (status, paths) in status.scopes.iter().zip([&project, &user]) {
        assert_eq!(status.scope, paths.scope);
        assert_eq!(status.root, paths.root);
        assert!(!status.exists);
        assert_eq!(
            (status.revision, status.entries, status.summary_bytes),
            (None, 0, 0)
        );
    }
    assert_eq!(
        format_status(&status),
        format!(
            "Memory: disabled\nEnable it with \"memory\": {{ \"enabled\": true }} in settings, or set KIANA_MEMORY=1.\nWrites: requireApproval=on, rememberApproval=on, autoApproveSources=extraction\nProject scope: {} (not initialized)\nUser scope: {} (not initialized)\nWarnings (1):\n  - test warning",
            project.root.display(),
            user.root.display()
        )
    );
    let scopes = admin.list(None).unwrap();
    assert_eq!(
        format_list(&scopes),
        format!(
            "Project memory is not initialized ({}).\nUser memory is not initialized ({}).",
            project.root.display(),
            user.root.display()
        )
    );
    assert_eq!(
        admin.show(Project, ID).unwrap_err(),
        MemoryAdminError::NotFound {
            scope: Project,
            id: ID.into(),
        }
    );
    for error in [
        admin.audit(Project, 20).unwrap_err(),
        admin.entry_text(Project, ID).unwrap_err(),
        admin.rebuild(Project, true).unwrap_err(),
    ] {
        assert_eq!(
            error,
            MemoryAdminError::Absent {
                scope: Project,
                root: project.root.clone()
            }
        );
    }
    assert!(!root.join(".kiana").exists());
    assert!(!root.join("home").exists());
}

#[test]
fn disabled_admin_lists_shows_and_audits_seeded_entries() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = ScopePaths::project_at(root);
    let user = ScopePaths::user_at(root.join("home"));
    seed(&project, ID);
    seed(&project, "other-rule");
    seed(&user, "user-rule");
    fs::write(
        &project.summary_path,
        "<!-- kiana-memory-summary: 1 -->\n摘要\n",
    )
    .unwrap();
    let admin = admin(root);

    let status = admin.status().unwrap();
    assert!(!status.enabled);
    assert_eq!(status.scopes[0].revision, Some(2));
    assert_eq!(status.scopes[0].entries, 2);
    assert_eq!(status.scopes[0].summary_bytes, "摘要".len());
    assert_eq!(status.scopes[1].entries, 1);

    let scopes = admin.list(None).unwrap();
    assert_eq!(scopes[0].entries[0].id, ID);
    assert_eq!(scopes[0].entries[0].bytes, BODY.len());
    assert_eq!(scopes[0].entries[1].id, "other-rule");
    assert_eq!(scopes[1].entries[0].id, "user-rule");
    assert_eq!(admin.list(Some(User)).unwrap(), scopes[1..]);
    assert_eq!(
        format_list(&scopes),
        format!(
            "Project memory (revision 2):\n  {ID}  user  {ID}  ({} chars)\n  other-rule  user  other-rule  ({} chars)\nUser memory (revision 1):\n  user-rule  user  user-rule  ({} chars)",
            BODY.len(),
            BODY.len(),
            BODY.len()
        )
    );

    let entry = admin.show(Project, ID).unwrap();
    assert_eq!(entry.body, BODY);
    assert_eq!(entry.bytes, BODY.len());
    assert_eq!(entry.path, project.entry_path(ID));
    assert_eq!(
        format_show(&entry),
        format!(
            "id: {ID}\nname: {ID}\ndescription: Deploy guidance\ntype: user\nrevision: 1\npath: {}\n\n---\n\n{BODY}",
            entry.path.display()
        )
    );
    assert_eq!(
        admin.entry_text(Project, ID).unwrap(),
        fs::read_to_string(&entry.path).unwrap()
    );

    let audit = admin.audit(Project, 1).unwrap();
    assert_eq!(audit.total, 2);
    assert_eq!(audit.records.len(), 1);
    let record: &kiana_session::AuditRecord = &audit.records[0];
    assert_eq!(record.entry.as_deref(), Some("other-rule"));
    assert_eq!(
        format_audit(&audit, 1),
        format!(
            "Audit (project, last 1 of 2):\nts_ms={} source=tool op=add outcome=applied entry=other-rule revision=2",
            record.ts_ms
        )
    );
    assert!(admin.audit(Project, 0).unwrap().records.is_empty());

    let missing = admin.show(Project, "missing").unwrap_err();
    assert_eq!(
        missing.to_string(),
        "Memory entry not found: missing (project scope). Try \"/memory list\"."
    );
    for error in [
        admin.show(Project, "../escape").unwrap_err(),
        admin.entry_text(Project, "../escape").unwrap_err(),
        admin
            .replace_from_text(Project, "../escape", "")
            .unwrap_err(),
    ] {
        assert_eq!(error, MemoryAdminError::InvalidId("../escape".into()));
    }
}

#[test]
fn partially_initialized_scope_can_be_read_without_creating_files() {
    let temp = tempfile::tempdir().unwrap();
    let project = ScopePaths::project_at(temp.path());
    fs::create_dir_all(&project.root).unwrap();
    let admin = admin(temp.path());
    assert_eq!(admin.status().unwrap().scopes[0].revision, Some(0));
    assert_eq!(
        format_list(&admin.list(Some(Project)).unwrap()),
        "Project memory: no entries."
    );
    let audit = admin.audit(Project, 20).unwrap();
    assert_eq!(format_audit(&audit, 20), "Audit (project, last 0 of 0):");
    assert_eq!(fs::read_dir(&project.root).unwrap().count(), 0);
}

#[test]
fn corrupt_files_are_read_only_until_rebuild() {
    let temp = tempfile::tempdir().unwrap();
    let project = ScopePaths::project_at(temp.path());
    seed(&project, ID);
    let admin = admin(temp.path());
    fs::write(&project.index_path, b"garbage\xff").unwrap();
    let index_backup = project.root.join("MEMORY.md.bak");
    assert_eq!(
        admin.list(Some(Project)).unwrap_err(),
        MemoryAdminError::Corrupt {
            path: project.index_path.clone(),
            backup: None
        }
    );
    assert!(matches!(
        admin.status(),
        Err(MemoryAdminError::Corrupt { .. })
    ));
    assert!(!index_backup.exists());

    let rebuilt = admin.rebuild(Project, false).unwrap();
    assert!(rebuilt.changed);
    assert_eq!((rebuilt.entries, rebuilt.revision), (1, 1));
    assert_eq!(rebuilt.backup.as_ref(), Some(&index_backup));
    assert_eq!(fs::read(&index_backup).unwrap(), b"garbage\xff");
    assert_eq!(
        format_rebuild(&rebuilt),
        format!(
            "Rebuilt project memory index: 1 entries, revision 1.\nBacked up previous index to {}.",
            index_backup.display()
        )
    );
    assert_eq!(admin.list(Some(Project)).unwrap()[0].entries.len(), 1);

    let original = fs::read(&project.index_path).unwrap();
    let modified = fs::metadata(&project.index_path)
        .unwrap()
        .modified()
        .unwrap();
    let audit = fs::read(&project.audit_path).unwrap();
    let repeated = admin.rebuild(Project, false).unwrap();
    assert!(!repeated.changed);
    assert_eq!(repeated.revision, rebuilt.revision);
    assert_eq!(repeated.backup, None);
    assert_eq!(
        format_rebuild(&repeated),
        "Project memory index is up to date (revision 1)."
    );
    assert_eq!(fs::read(&project.index_path).unwrap(), original);
    assert_eq!(
        fs::metadata(&project.index_path)
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );
    assert_eq!(fs::read(&project.audit_path).unwrap(), audit);
    assert_eq!(fs::read(&index_backup).unwrap(), b"garbage\xff");

    let entry = project.entry_path(ID);
    fs::write(&entry, "malformed entry").unwrap();
    for error in [
        admin.show(Project, ID).unwrap_err(),
        admin.list(Some(Project)).unwrap_err(),
    ] {
        assert_eq!(
            error,
            MemoryAdminError::Corrupt {
                path: entry.clone(),
                backup: None
            }
        );
    }
    assert_eq!(admin.entry_text(Project, ID).unwrap(), "malformed entry");
    assert!(!entry.with_extension("md.bak").exists());
}

#[test]
fn rebuild_requires_force_for_unknown_index_version() {
    let temp = tempfile::tempdir().unwrap();
    let project = ScopePaths::project_at(temp.path());
    seed(&project, ID);
    let admin = admin(temp.path());
    let unsupported = "<!-- kiana-memory-format: 99 -->\n<!-- revision: 7 -->\n";
    let backup = project.root.join("MEMORY.md.bak");
    fs::write(&project.index_path, unsupported).unwrap();

    let error = MemoryAdminError::UnsupportedVersion {
        path: project.index_path.clone(),
        version: 99,
    };
    assert_eq!(admin.list(Some(Project)).unwrap_err(), error);
    assert_eq!(admin.rebuild(Project, false).unwrap_err(), error);
    assert_eq!(
        error.to_string(),
        "Error: memory index uses unsupported format version 99; rerun with --force to rebuild it."
    );
    assert_eq!(
        fs::read_to_string(&project.index_path).unwrap(),
        unsupported
    );
    assert!(!backup.exists());

    let rebuilt = admin.rebuild(Project, true).unwrap();
    assert!(rebuilt.changed);
    assert_eq!(rebuilt.revision, 8);
    assert_eq!(rebuilt.backup, Some(backup.clone()));
    assert_eq!(fs::read_to_string(&backup).unwrap(), unsupported);
    assert_eq!(admin.list(Some(Project)).unwrap()[0].revision, Some(8));
}

#[test]
fn rebuild_reports_lock_timeout() {
    let temp = tempfile::tempdir().unwrap();
    let project = ScopePaths::project_at(temp.path());
    seed(&project, ID);
    let lock = kiana_memory::FileLock::acquire(&project.lock_path, Duration::from_secs(1)).unwrap();
    let mut resolution = resolution(temp.path());
    resolution.config.lock_timeout = Duration::from_millis(10);
    let admin = MemoryAdmin::from_resolution(resolution, temp.path().to_str().unwrap(), None);
    let index = fs::read(&project.index_path).unwrap();
    let error = admin.rebuild(Project, false).unwrap_err();
    assert!(matches!(error, MemoryAdminError::LockTimeout(_)));
    assert!(
        error
            .to_string()
            .starts_with("memory lock timed out after ")
    );
    assert_eq!(fs::read(&project.index_path).unwrap(), index);
    drop(lock);
}

#[test]
fn replace_approves_redacts_and_reports_entry_revision() {
    let temp = tempfile::tempdir().unwrap();
    let project = ScopePaths::project_at(temp.path());
    seed(&project, ID);
    seed(&project, "other-rule");
    let admin = admin(temp.path());
    let original = admin.entry_text(Project, ID).unwrap();
    let secret = "sk-ant-abcdefghijklmnopqrstuvwxyz012345";
    let edited = original.replace(BODY, &format!("Updated body. Key: {secret}"));
    let result = admin.replace_from_text(Project, ID, &edited).unwrap();
    assert_eq!(
        (result.scope, result.id.as_str(), result.revision),
        (Project, ID, 2)
    );
    let stored = admin.show(Project, ID).unwrap();
    assert_eq!(stored.revision, 2);
    assert!(stored.body.contains("Updated body."));
    assert!(!stored.body.contains(secret));
    let audit = admin.audit(Project, 1).unwrap();
    assert_eq!(audit.total, 3);
    let record = &audit.records[0];
    assert_eq!(record.entry.as_deref(), Some(ID));
    assert_eq!(record.source, "approval");
    assert_eq!(record.op, "replace");
    assert_eq!(record.outcome, "applied");
    assert_eq!(record.revision, Some(3));
    assert_eq!(record.redactions, 1);

    assert_eq!(
        admin.replace_from_text(Project, ID, &original).unwrap_err(),
        MemoryAdminError::PinnedEntryChanged
    );
    assert_eq!(admin.audit(Project, 1).unwrap().total, 3);
}

#[test]
fn replace_saves_invalid_edits_and_refuses_changed_ids() {
    let temp = tempfile::tempdir().unwrap();
    let project = ScopePaths::project_at(temp.path());
    seed(&project, ID);
    let admin = admin(temp.path());
    let original = admin.entry_text(Project, ID).unwrap();
    let audit = fs::read(&project.audit_path).unwrap();
    let invalid = "no frontmatter\n";
    let error = admin.replace_from_text(Project, ID, invalid).unwrap_err();
    let MemoryAdminError::InvalidFormat {
        saved_path: Some(saved),
        ..
    } = error
    else {
        panic!("expected a saved edit, got {error:?}");
    };
    assert_eq!(
        saved.parent(),
        Some(project.state_dir.join("rejected-edits").as_path())
    );
    assert!(
        saved
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("deploy-rule-")
    );
    assert_eq!(fs::read_to_string(&saved).unwrap(), invalid);

    let edited = original.replace("id: deploy-rule", "id: changed-id");
    assert_eq!(
        admin.replace_from_text(Project, ID, &edited).unwrap_err(),
        MemoryAdminError::IdChanged {
            old: ID.into(),
            new: "changed-id".into()
        }
    );
    assert!(!project.entry_path("changed-id").exists());
    assert_eq!(admin.entry_text(Project, ID).unwrap(), original);
    assert_eq!(fs::read(&project.audit_path).unwrap(), audit);
    assert_eq!(fs::read_dir(saved.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn standalone_status_converts_extraction_outcome() {
    let temp = tempfile::tempdir().unwrap();
    let extraction = ExtractionOutcome {
        status: ExtractionStatus::Failed,
        sessions_seen: 4,
        sessions_processed: 1,
        entries_written: 2,
        unmerged_updates: 1,
        bytes_written: 120,
        skipped: Vec::new(),
        errors: vec!["provider failed".into()],
        revision: Some(3),
        watermark_ms: 40,
    };
    let admin = MemoryAdmin::from_resolution(
        resolution(temp.path()),
        temp.path().to_str().unwrap(),
        Some(extraction),
    );
    let status = admin.status().unwrap();
    assert!(kiana_session::memory_admin::format_status(&status).contains("有 1 项记忆更新未合并"));
    let summary = status.last_extraction.unwrap();
    assert_eq!(summary.unmerged_updates, 1);
    assert_eq!(summary.status, "failed");
    assert_eq!(summary.entries_written, 2);
    assert_eq!(summary.watermark_ms, 40);
    assert_eq!(summary.errors, ["provider failed"]);
}

#[tokio::test]
async fn session_memory_admin_reads_live_audit_and_extraction() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let project = ScopePaths::at_root(Project, temp.path().join("project-memory"));
        let user = ScopePaths::user_at(temp.path().join("home"));
        let session_dir = temp.path().join("empty-sessions");
        fs::create_dir(&session_dir).unwrap();
        seed(&project, ID);
        seed(&user, "user-rule");
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            settings: Some(settings_from_json(
                json!({"background": {"model": "faux-1"}}),
            )),
            memory: Some(MemoryWiringOptions {
                enabled: true,
                auto_extract: true,
                root: Some(project.root.clone()),
                user_scope: false,
                user_root: Some(user.root.clone()),
                session_dir: Some(session_dir),
            }),
            ..Default::default()
        })
        .await;
        let admin = harness.session.memory_admin();
        assert!(admin.status().unwrap().enabled);
        assert_eq!(admin.show(Project, ID).unwrap().body, BODY);
        assert_eq!(admin.audit(Project, 1).unwrap().total, 1);
        assert_eq!(admin.audit(User, 1).unwrap().total, 1);

        let summary = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(summary) = admin.status().unwrap().last_extraction {
                    break summary;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("session extraction to publish its outcome");
        assert_eq!(summary.status, "no_sessions");
        assert_eq!(summary.entries_written, 0);
        harness.cleanup();
    })
    .await;
}
