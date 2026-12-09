//! WP11-AC09 的编辑往返与拒绝路径。

use std::fs;
#[cfg(unix)]
use std::{os::unix::fs::PermissionsExt, process::Command};

use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryError, MemoryScope::Project, MemoryService, MemoryStore,
    MemoryType, ScopePaths, WriteBatch, WriteSource, read_audit,
};
#[cfg(unix)]
use kiana_memory::{MemoryEntry, now_millis};
use kiana_session::memory_admin::{MemoryAdmin, MemoryAdminError};
use kiana_session::memory_config::MemoryResolution;

const ID: &str = "deploy-rule";
const BODY: &str = "Never deploy on Fridays.";

struct Fixture {
    _workspace: tempfile::TempDir,
    paths: ScopePaths,
    service: MemoryService,
    admin: MemoryAdmin,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ScopePaths::project_at(dir.path());
        let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
        let service = MemoryService::trusted(store);
        service
            .apply(WriteBatch::new().add(draft(BODY)), WriteSource::User)
            .unwrap();
        let admin = MemoryAdmin::from_resolution(
            MemoryResolution {
                enabled: false,
                options: Default::default(),
                config: MemoryConfig::default(),
                writes: Default::default(),
                diagnostics: Vec::new(),
            },
            dir.path().to_str().unwrap(),
            None,
        );
        Self {
            _workspace: dir,
            paths,
            service,
            admin,
        }
    }

    fn assert_no_applied_edit(&self) {
        let applied: Vec<_> = read_audit(&self.paths.audit_path)
            .unwrap()
            .into_iter()
            .filter(|record| record.outcome == "applied")
            .collect();
        assert_eq!(
            applied.len(),
            1,
            "only the seed should be applied: {applied:?}"
        );
        assert_eq!(applied[0].op, "add");
        assert_eq!(applied[0].entry.as_deref(), Some(ID));
    }

    #[cfg(unix)]
    fn run_editor(&self, script: &str) -> Result<String, MemoryAdminError> {
        let workspace = tempfile::tempdir().unwrap();
        let editor = workspace.path().join("editor.sh");
        let edit_file = workspace.path().join("edit.md");
        fs::write(&editor, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
        fs::set_permissions(&editor, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&edit_file, self.admin.entry_text(Project, ID).unwrap()).unwrap();

        let status = Command::new(editor)
            .arg(&edit_file)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        if !status.success() {
            assert_eq!(status.code(), Some(1));
            return Err(MemoryAdminError::EditorFailed(status.to_string()));
        }
        Ok(fs::read_to_string(edit_file).unwrap())
    }
}

fn draft(body: &str) -> MemoryEntryDraft {
    MemoryEntryDraft::new(ID, "Deploy guidance", MemoryType::User, body)
}

#[cfg(unix)]
#[test]
fn memory_edit_round_trip() {
    let fixture = Fixture::new();
    let original = fixture.admin.entry_text(Project, ID).unwrap();
    let edited = fixture
        .run_editor(
            r#"sed '/^Never deploy on Fridays\.$/d' "$1" > "$1.tmp"
printf '%s' 'updated body' >> "$1.tmp"
mv "$1.tmp" "$1""#,
        )
        .unwrap();
    assert_eq!(edited, original.replace(BODY, "updated body"));

    let update_started_at = now_millis();
    let outcome = fixture
        .admin
        .replace_from_text(Project, ID, &edited)
        .unwrap();
    let update_finished_at = now_millis();
    assert_eq!(
        format!(
            "Updated memory entry {} (revision {}, {} scope).",
            outcome.id,
            outcome.revision,
            outcome.scope.as_str()
        ),
        "Updated memory entry deploy-rule (revision 2, project scope)."
    );
    let entry = fixture.admin.show(Project, ID).unwrap();
    assert_eq!(entry.revision, 2);
    assert_eq!(entry.body, "updated body");
    let bytes = fs::read(fixture.paths.entry_path(ID)).unwrap();
    let persisted = MemoryEntry::from_file_bytes(&bytes).unwrap();
    let updated_at = persisted.updated_at_ms.unwrap();
    assert!((update_started_at..=update_finished_at).contains(&updated_at));

    let mut expected = MemoryEntry::from_file_bytes(edited.as_bytes()).unwrap();
    expected.revision = 2;
    expected.updated_at_ms = Some(updated_at);
    assert_eq!(bytes, expected.to_file_bytes());
}

#[cfg(unix)]
#[test]
fn memory_edit_rejects_invalid_format() {
    let fixture = Fixture::new();
    let path = fixture.paths.entry_path(ID);
    let original = fs::read(&path).unwrap();
    let edited = fixture
        .run_editor(r#"printf '%s\n' '---' 'invalid frontmatter' '---' 'draft body' > "$1""#)
        .unwrap();
    let error = fixture
        .admin
        .replace_from_text(Project, ID, &edited)
        .unwrap_err();
    let MemoryAdminError::InvalidFormat {
        reason,
        saved_path: Some(saved),
    } = &error
    else {
        panic!("expected invalid format with a saved edit, got {error:?}");
    };
    let rejected_dir = fixture.paths.state_dir.join("rejected-edits");
    assert_eq!(saved.parent(), Some(rejected_dir.as_path()));
    let timestamp = saved
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_prefix("deploy-rule-")
        .expect("rejected edit filename starts with the entry ID");
    assert!(timestamp.parse::<u64>().unwrap() > 0);
    assert_eq!(saved.extension().unwrap(), "md");
    assert_eq!(fs::read_dir(rejected_dir).unwrap().count(), 1);
    assert_eq!(fs::read(saved).unwrap(), edited.as_bytes());
    assert_eq!(
        error.to_string(),
        format!(
            "Memory entry was not updated: {reason}. Your edit was saved to {}.",
            saved.display()
        )
    );
    assert_eq!(fs::read(path).unwrap(), original);
    fixture.assert_no_applied_edit();
}

#[cfg(unix)]
#[test]
fn memory_edit_rejects_id_change() {
    let fixture = Fixture::new();
    let path = fixture.paths.entry_path(ID);
    let original = fs::read(&path).unwrap();
    let edited = fixture
        .run_editor(
            r#"sed 's/^id: deploy-rule$/id: changed-id/' "$1" > "$1.tmp"
mv "$1.tmp" "$1""#,
        )
        .unwrap();
    let error = fixture
        .admin
        .replace_from_text(Project, ID, &edited)
        .unwrap_err();
    assert_eq!(
        error,
        MemoryAdminError::IdChanged {
            old: ID.into(),
            new: "changed-id".into(),
        }
    );
    assert_eq!(
        error.to_string(),
        "Memory entry id cannot be changed (was deploy-rule, got changed-id)."
    );
    assert_eq!(fixture.admin.show(Project, ID).unwrap().id, ID);
    assert_eq!(fs::read(path).unwrap(), original);
    assert!(!fixture.paths.entry_path("changed-id").exists());
    fixture.assert_no_applied_edit();
}

#[cfg(unix)]
#[test]
fn memory_edit_editor_failure() {
    let fixture = Fixture::new();
    let path = fixture.paths.entry_path(ID);
    let original = fs::read(&path).unwrap();
    let index = fs::read(&fixture.paths.index_path).unwrap();
    let audit = fs::read(&fixture.paths.audit_path).unwrap();
    let error = fixture
        .run_editor(
            r#"printf '%s\n' 'unsaved draft' > "$1"
exit 1"#,
        )
        .unwrap_err();
    assert!(matches!(error, MemoryAdminError::EditorFailed(_)));
    assert_eq!(
        error.to_string(),
        "External editor failed; memory entry was not updated."
    );
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read(&fixture.paths.index_path).unwrap(), index);
    assert_eq!(fs::read(&fixture.paths.audit_path).unwrap(), audit);
    assert_eq!(fixture.admin.show(Project, ID).unwrap().revision, 1);
    fixture.assert_no_applied_edit();
}

#[test]
fn memory_edit_pinned_change_retries() {
    let fixture = Fixture::new();
    let original = fixture.admin.entry_text(Project, ID).unwrap();
    let staged = fixture
        .service
        .stage_replace(ID, "", draft("updated body"), 1, WriteSource::User)
        .unwrap();
    let concurrent_edit =
        original
            .replace(BODY, "Concurrent edit.")
            .replacen("revision: 1", "revision: 2", 1);
    let path = fixture.paths.entry_path(ID);
    fs::write(&path, &concurrent_edit).unwrap();

    let error = fixture.service.approve(&staged, 2).unwrap_err();
    assert!(matches!(error, MemoryError::PinnedEntryChanged { .. }));
    let stale_edit = original.replace(BODY, "updated body");
    let admin_error = fixture
        .admin
        .replace_from_text(Project, ID, &stale_edit)
        .unwrap_err();
    assert_eq!(admin_error, MemoryAdminError::PinnedEntryChanged);
    assert!(admin_error.to_string().contains("run the command again"));
    assert_eq!(fs::read(path).unwrap(), concurrent_edit.as_bytes());
    fixture.assert_no_applied_edit();
}
