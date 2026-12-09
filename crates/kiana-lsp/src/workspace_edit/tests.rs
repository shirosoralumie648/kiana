use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::TempDir;
use url::Url;

use super::{Directory, WorkspaceEditError, WorkspaceEditPlan, commit};

fn file(root: &TempDir, name: &str, text: &str) -> Url {
    let path = root.path().join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    Url::from_file_path(path).unwrap()
}

fn change(uri: &Url, edits: Vec<Value>) -> Value {
    json!({"changes": { uri.as_str(): edits }})
}

fn edit(start: (u32, u32), end: (u32, u32), text: &str) -> Value {
    json!({
        "range": {
            "start": {"line": start.0, "character": start.1},
            "end": {"line": end.0, "character": end.1}
        },
        "newText": text
    })
}

fn replace() -> Value {
    edit((0, 0), (0, 3), "new")
}

fn text_at(root: &TempDir, path: &str) -> String {
    fs::read_to_string(root.path().join(path)).unwrap()
}

fn assert_no_temporary_files(root: &Path) {
    assert!(fs::read_dir(root).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".kiana-lsp-")
    }));
}

#[test]
fn previews_and_applies_cjk_astral_and_mixed_newline_edits() {
    let root = tempfile::tempdir().unwrap();
    let before = "甲😀乙\r\n左🌍右\n完\r末\r\n";
    let uri = file(&root, "nested/中文😀.rs", before);
    let payload = change(
        &uri,
        vec![
            edit((4, 0), (4, 0), "尾"),
            edit((1, 1), (1, 3), "🚀"),
            edit((0, 1), (0, 3), "双"),
            edit((2, 1), (3, 0), "\n"),
        ],
    );
    let plan = WorkspaceEditPlan::new(root.path(), &payload).unwrap();

    let [entry] = plan.preview() else {
        panic!("expected exactly one changed file");
    };
    let after = "甲双乙\r\n左🚀右\n完\n末\r\n尾";
    assert_eq!(entry.uri(), &uri);
    assert_eq!(entry.before(), before);
    assert_eq!(entry.after(), after);
    assert_eq!(text_at(&root, "nested/中文😀.rs"), before);
    plan.apply().unwrap();

    assert_eq!(text_at(&root, "nested/中文😀.rs"), after);
    assert_no_temporary_files(&root.path().join("nested"));
}

#[test]
fn rejects_surrogate_halves_out_of_range_columns_and_lines() {
    let root = tempfile::tempdir().unwrap();
    let uri = file(&root, "main.rs", "中😀\r\n次");
    for invalid in [(0, 2), (0, 4), (1, 2), (2, 0), (u32::MAX, 0)] {
        let payload = change(&uri, vec![edit(invalid, invalid, "!")]);
        assert!(matches!(
            WorkspaceEditPlan::new(root.path(), &payload),
            Err(WorkspaceEditError::InvalidPosition { position, .. })
                if (position.line, position.character) == invalid
        ));
    }
    assert_eq!(text_at(&root, "main.rs"), "中😀\r\n次");
}

#[test]
fn stable_insert_order_and_overlap_rules_follow_lsp() {
    let root = tempfile::tempdir().unwrap();
    let uri = file(&root, "main.rs", "abcdef");
    let payload = change(
        &uri,
        vec![
            edit((0, 4), (0, 5), "Z"),
            edit((0, 1), (0, 1), "1"),
            edit((0, 1), (0, 1), "2"),
            edit((0, 1), (0, 3), "3"),
        ],
    );
    let plan = WorkspaceEditPlan::new(root.path(), &payload).unwrap();
    assert_eq!(plan.preview()[0].after(), "a123dZf");
    for edits in [
        vec![edit((0, 1), (0, 3), "x"), edit((0, 2), (0, 2), "y")],
        vec![edit((0, 2), (0, 1), "x")],
        vec![edit((0, 1), (0, 3), "x"), edit((0, 1), (0, 1), "y")],
    ] {
        assert!(matches!(
            WorkspaceEditPlan::new(root.path(), &change(&uri, edits)),
            Err(WorkspaceEditError::ConflictingRanges(_))
        ));
    }
}

#[test]
fn applies_ordered_document_changes_and_rechecks_document_version() {
    let root = tempfile::tempdir().unwrap();
    let uri = file(&root, "main.rs", "old");
    let other = file(&root, "other.rs", "old");
    let payload = json!({
        "changes": { uri.as_str(): [edit((0, 0), (0, 3), "ignored alternate")] },
        "documentChanges": [
            {"textDocument": {"uri": uri.as_str(), "version": 3}, "edits": [replace()]},
            {"textDocument": {"uri": uri.as_str(), "version": 3},
                "edits": [edit((0, 3), (0, 3), "😀")]},
            {"textDocument": {"uri": other.as_str(), "version": null}, "edits": [replace()]}
        ]
    });
    assert!(matches!(
        WorkspaceEditPlan::new(root.path(), &payload),
        Err(WorkspaceEditError::StaleVersion {
            expected: 3,
            actual: None,
            ..
        })
    ));
    let plan = WorkspaceEditPlan::with_document_versions(root.path(), &payload, |requested| {
        (requested == &uri).then_some(3)
    })
    .unwrap();
    assert_eq!(plan.preview()[0].version(), Some(3));
    assert_eq!(plan.preview()[1].version(), None);
    assert!(matches!(
        plan.apply_with_document_versions(|_| Some(4)),
        Err(WorkspaceEditError::StaleVersion {
            expected: 3,
            actual: Some(4),
            ..
        })
    ));
    assert_eq!(text_at(&root, "main.rs"), "old");
    assert_eq!(text_at(&root, "other.rs"), "old");
    plan.apply_with_document_versions(|_| Some(3)).unwrap();
    assert_eq!(text_at(&root, "main.rs"), "new😀");
    assert_eq!(text_at(&root, "other.rs"), "new");
}

#[test]
fn refuses_outside_uris_and_resource_operations_before_any_write() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let local = file(&root, "main.rs", "old");
    let outside_uri = file(&outside, "main.rs", "old");
    for rejected_uri in [
        outside_uri.to_string(),
        format!("{local}?q=1"),
        format!("{local}#fragment"),
        "file://example.com/elsewhere.rs".to_owned(),
        "https://example.com/elsewhere.rs".to_owned(),
    ] {
        let payload = json!({
            "changes": { local.as_str(): [replace()], rejected_uri: [replace()] },
        });
        assert!(matches!(
            WorkspaceEditPlan::new(root.path(), &payload),
            Err(WorkspaceEditError::InvalidTarget(_))
        ));
    }
    let payload = json!({
        "documentChanges": [
            {"textDocument": {"uri": local.as_str(), "version": null}, "edits": [replace()]},
            {"kind": "delete", "uri": outside_uri.as_str()},
        ],
    });
    assert!(matches!(
        WorkspaceEditPlan::new(root.path(), &payload),
        Err(WorkspaceEditError::UnsupportedOperation(ref kind)) if kind == "delete"
    ));
    assert_eq!(text_at(&root, "main.rs"), "old");
    assert_eq!(text_at(&outside, "main.rs"), "old");
}

#[test]
fn rejects_intervening_disk_changes_in_preflight() {
    let root = tempfile::tempdir().unwrap();
    let a = file(&root, "a.rs", "old");
    let b = file(&root, "b.rs", "old");
    let payload = json!({"changes": { a.as_str(): [replace()], b.as_str(): [replace()] }});
    let plan = WorkspaceEditPlan::new(root.path(), &payload).unwrap();
    fs::write(root.path().join("b.rs"), "changed since preview").unwrap();

    assert!(
        matches!(plan.apply(), Err(WorkspaceEditError::Changed(path)) if path.ends_with("b.rs"))
    );
    assert_eq!(text_at(&root, "a.rs"), "old");
    assert_eq!(text_at(&root, "b.rs"), "changed since preview");
    assert_no_temporary_files(root.path());
}

#[test]
fn late_failure_rolls_back_files_already_published() {
    let root = tempfile::tempdir().unwrap();
    let a = file(&root, "a.rs", "old");
    let b = file(&root, "b.rs", "old");
    let payload = json!({"changes": { a.as_str(): [replace()], b.as_str(): [replace()] }});
    let plan = WorkspaceEditPlan::new(root.path(), &payload).unwrap();
    let directory = Directory::open(&plan.root).unwrap();
    let mut staged = plan.stage(&directory).unwrap();
    let old_modified = fs::metadata(root.path().join("a.rs"))
        .unwrap()
        .modified()
        .unwrap();
    fs::write(root.path().join("b.rs"), "changed before publication").unwrap();

    assert!(
        matches!(commit(&directory, &mut staged), Err(WorkspaceEditError::Changed(path))
            if path.ends_with("b.rs"))
    );
    drop(staged);
    assert_eq!(text_at(&root, "a.rs"), "old");
    assert_eq!(text_at(&root, "b.rs"), "changed before publication");
    assert_eq!(
        fs::metadata(root.path().join("a.rs"))
            .unwrap()
            .modified()
            .unwrap(),
        old_modified
    );
    assert_no_temporary_files(root.path());
}

#[test]
fn rollback_preserves_an_external_edit_after_publication() {
    let root = tempfile::tempdir().unwrap();
    let uri = file(&root, "main.rs", "old");
    let plan = WorkspaceEditPlan::new(root.path(), &change(&uri, vec![replace()])).unwrap();
    let directory = Directory::open(&plan.root).unwrap();
    let mut staged = plan.stage(&directory).unwrap();
    staged[0].publish(&directory).unwrap();
    assert_eq!(text_at(&root, "main.rs"), "new");
    fs::write(root.path().join("main.rs"), "external").unwrap();

    assert!(matches!(
        staged[0].rollback(&directory),
        Err(WorkspaceEditError::Changed(_))
    ));
    assert_eq!(text_at(&root, "main.rs"), "external");
    drop(staged);
    assert_no_temporary_files(root.path());
}

#[cfg(unix)]
#[test]
fn symlink_and_hardlink_targets_and_symlink_parent_swap_are_rejected() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let local = file(&root, "src/main.rs", "old");
    let other = file(&outside, "main.rs", "old");
    fs::hard_link(other.to_file_path().unwrap(), root.path().join("hard.rs")).unwrap();
    symlink(other.to_file_path().unwrap(), root.path().join("link.rs")).unwrap();
    symlink(outside.path(), root.path().join("escape")).unwrap();
    for path in ["hard.rs", "link.rs", "escape/main.rs"] {
        let uri = Url::from_file_path(root.path().join(path)).unwrap();
        assert!(matches!(
            WorkspaceEditPlan::new(root.path(), &change(&uri, vec![replace()])),
            Err(WorkspaceEditError::Io { .. })
        ));
    }

    let plan = WorkspaceEditPlan::new(root.path(), &change(&local, vec![replace()])).unwrap();
    let directory = Directory::open(&plan.root).unwrap();
    let mut staged = plan.stage(&directory).unwrap();
    fs::rename(root.path().join("src"), root.path().join("original")).unwrap();
    symlink(outside.path(), root.path().join("src")).unwrap();

    assert!(commit(&directory, &mut staged).is_err());
    assert_eq!(text_at(&root, "original/main.rs"), "old");
    assert_eq!(text_at(&outside, "main.rs"), "old");
    drop(staged);
    assert_no_temporary_files(&root.path().join("original"));
}

#[cfg(unix)]
#[test]
fn respects_read_only_files_and_preserves_unix_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let uri = file(&root, "main.rs", "old");
    let path = uri.to_file_path().unwrap();
    let payload = change(&uri, vec![replace()]);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    assert!(matches!(
        WorkspaceEditPlan::new(root.path(), &payload),
        Err(WorkspaceEditError::Io { source, .. }) if source.kind() == std::io::ErrorKind::PermissionDenied
    ));
    assert_eq!(text_at(&root, "main.rs"), "old");

    fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
    let plan = WorkspaceEditPlan::new(root.path(), &payload).unwrap();
    plan.apply().unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o751
    );
}
