use std::{fs, process::Command};

use kiana_memory::{MemoryReference, MemoryReferenceLocator, content_digest};

use super::*;

#[tokio::test]
async fn recall_resolves_code_anchors_against_the_workspace() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let result = Command::new("git")
            .args(args)
            .current_dir(workspace.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=Memory Test",
        "-c",
        "user.email=memory@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-qm",
        "Recall fixture",
    ]);
    let head = git(&["rev-parse", "HEAD"]);
    let paths = ScopePaths::project_in(home.path().join(".kiana"), workspace.path()).unwrap();
    let source = "fn publish_release() {}";
    fs::write(workspace.path().join("release.rs"), source).unwrap();

    let memory = SessionMemory::new(
        &MemoryWiringOptions {
            enabled: true,
            root: Some(paths.root.clone()),
            ..MemoryWiringOptions::default()
        },
        workspace.path().to_str().unwrap(),
        None,
        true,
        true,
    )
    .unwrap()
    .unwrap();
    let body = "Publish release artifacts from the dedicated release task.";
    let mut entry = MemoryEntry::from_draft(
        MemoryEntryDraft::new(
            "publish release",
            "publish release",
            MemoryType::Reference,
            body,
        ),
        "publish-release".into(),
        1,
    );
    entry.repo_fingerprint = paths.reference_fingerprint();
    entry.references.push(MemoryReference {
        anchor_version: 1,
        file_path: "release.rs".into(),
        commit_sha: head.trim().to_owned(),
        symbol_or_line_hash: MemoryReferenceLocator::LineHash(content_digest(source.as_bytes())),
    });
    fs::write(paths.entry_path(&entry.id), entry.to_file_bytes()).unwrap();

    let report = memory.recall_report("publish release").await.unwrap();
    let [selected] = report.selected.as_slice() else {
        panic!("expected one recalled memory, got {:?}", report.selected);
    };
    assert!(!selected.requires_reverification);
    assert_eq!(selected.body, body);
    assert!(report.message.unwrap().content.contains(body));
}

#[test]
fn disabled_options_do_not_create_a_store() {
    let dir = tempfile::tempdir().unwrap();
    let memory = SessionMemory::new(
        &MemoryWiringOptions::default(),
        dir.path().to_str().unwrap(),
        None,
        false,
        true,
    )
    .unwrap();
    assert!(memory.is_none());
    assert!(!dir.path().join(".kiana").exists());
}
