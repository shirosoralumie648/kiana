use super::*;
use crate::entry::{MemoryEntryDraft, MemoryType, ReferenceIndex};

#[test]
fn citations_follow_unchanged_lines_across_commits_and_detect_drift() {
    let workspace = tempfile::tempdir().unwrap();
    let source = workspace.path().join("app.rs");
    let fingerprint = format!("local:{}", "a".repeat(64));
    let commit_sha = "1".repeat(40);
    fs::write(&source, "fn thing() {}\nfn other() {}\n").unwrap();
    let requests = [
        ReferenceRequest {
            file_path: "app.rs".into(),
            target: ReferenceTarget::Line(1),
        },
        ReferenceRequest {
            file_path: "app.rs".into(),
            target: ReferenceTarget::Symbol("other".into()),
        },
    ];
    let mut entry = MemoryEntry::from_draft(
        MemoryEntryDraft::new("App", "Description", MemoryType::Reference, "fact"),
        "app".into(),
        2,
    );
    entry.references = capture_references_at(workspace.path(), &commit_sha, &requests).unwrap();
    entry.repo_fingerprint = Some(fingerprint.clone());
    let stored = MemoryEntry::from_file_bytes(&entry.to_file_bytes()).unwrap();
    let index = ReferenceIndex::from_entries([&stored]);
    assert_eq!(index.lookup(&fingerprint, "app.rs").len(), 2);
    assert_eq!(index.lookup(&fingerprint, "app.rs")[0].entry_revision, 2);

    let verify = || {
        let mut state = AnchorState::new(
            Some(workspace.path()),
            Some(&fingerprint),
            &Manifest::default(),
        );
        state.head.set(Some("2".repeat(40))).unwrap();
        state.references_match(&stored)
    };
    fs::write(
        &source,
        "// unrelated change\nfn thing() {}\nfn other() {}\n",
    )
    .unwrap();
    assert!(verify());
    fs::write(
        &source,
        "fn thing() {}\nfn other() {}\n// other is ambiguous\n",
    )
    .unwrap();
    assert!(!verify());
    fs::write(&source, "fn thing() { panic!() }\nfn other() {}\n").unwrap();
    assert!(!verify());

    let invalid = [ReferenceRequest {
        file_path: "../outside.rs".into(),
        target: ReferenceTarget::Line(1),
    }];
    assert!(capture_references_at(workspace.path(), &commit_sha, &invalid).is_err());
}

#[cfg(unix)]
#[test]
fn code_anchors_refuse_symlinks_in_the_path_even_when_the_target_is_inside() {
    use std::os::unix::fs::symlink;

    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/real.rs"), "fn unique() {}\n").unwrap();
    symlink("src", root.join("alias")).unwrap();
    symlink("real.rs", root.join("src/link.rs")).unwrap();
    assert!(read_source(root, "src/real.rs").is_some());
    assert!(read_source(root, "alias/real.rs").is_none());
    assert!(read_source(root, "src/link.rs").is_none());
}
