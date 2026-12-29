use super::*;

#[test]
fn snapshot_for_path_treats_missing_as_new_and_skips_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.txt");
    let snapshot = snapshot_for_path(missing.clone()).unwrap();
    assert_eq!(snapshot.path, missing);
    assert!(snapshot.old_text.is_none());

    let existing = dir.path().join("existing.txt");
    std::fs::write(&existing, "old").unwrap();
    let snapshot = snapshot_for_path(existing.clone()).unwrap();
    assert_eq!(snapshot.old_text.as_deref(), Some("old"));

    let binary = dir.path().join("binary.bin");
    std::fs::write(&binary, [0xff, 0xfe]).unwrap();
    assert!(snapshot_for_path(binary).is_none());
}

#[test]
fn actual_diffs_skips_unreadable_files_instead_of_faking_a_delete() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("binary.bin");
    std::fs::write(&binary, [0xff, 0xfe]).unwrap();
    let snapshot = FileSnapshot {
        path: binary,
        old_text: Some("old text".to_string()),
    };
    assert!(actual_diffs(&[snapshot]).is_empty());

    let snapshot = FileSnapshot {
        path: dir.path().to_path_buf(),
        old_text: Some("old text".to_string()),
    };
    assert!(actual_diffs(&[snapshot]).is_empty());
}

#[test]
fn actual_diffs_still_reports_a_deleted_file() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("gone.txt");
    let snapshot = FileSnapshot {
        path: missing.clone(),
        old_text: Some("old text".to_string()),
    };
    let diffs = actual_diffs(&[snapshot]);
    assert_eq!(diffs.len(), 1);
    assert_eq!(diffs[0].path, missing);
    assert_eq!(diffs[0].old_text.as_deref(), Some("old text"));
    assert_eq!(diffs[0].new_text, "");
}

#[test]
fn new_empty_file_still_produces_a_diff() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.txt");
    std::fs::write(&path, "").unwrap();
    let snapshot = FileSnapshot {
        path: path.clone(),
        old_text: None,
    };

    let preview = write_preview(&snapshot, &json!({"content": ""})).unwrap();
    assert!(preview.old_text.is_none());
    assert_eq!(preview.new_text, "");

    let diffs = actual_diffs(&[snapshot]);
    assert_eq!(diffs.len(), 1);
    assert!(diffs[0].old_text.is_none());
    assert_eq!(diffs[0].new_text, "");
}
