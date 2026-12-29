use std::fs;

use super::*;
use crate::daemon::transport::ide::tests::TempDir;

fn fixture_git(root: &Path, args: &[&str]) {
    let result = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn status_reports_submodule_pointer_and_inner_changes_without_writing() {
    let directory = TempDir::new();
    let root = directory.path();
    let source = root.join("source");
    let parent = root.join("parent");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&parent).unwrap();
    fixture_git(&source, &["init", "-q"]);
    fs::write(source.join("tracked"), "one").unwrap();
    fixture_git(&source, &["add", "tracked"]);
    fixture_git(&source, &["commit", "-qm", "first"]);
    fixture_git(&parent, &["init", "-q"]);
    fixture_git(
        &parent,
        &["submodule", "add", "-q", source.to_str().unwrap(), "sub"],
    );
    fixture_git(&parent, &["commit", "-qam", "parent"]);
    // Space::open_with_trust supplies a canonical root to the Git endpoints.
    let canonical_parent = parent.canonicalize().unwrap();
    if parent != canonical_parent {
        assert!(status(&parent, false).is_err());
    }
    let parent = canonical_parent;
    let sub = parent.join("sub");
    assert!(status(&parent, false).unwrap().get("submodules").is_none());
    let clean = status(&parent, true).unwrap();
    assert!(clean["changelists"].as_array().unwrap().is_empty());
    assert_eq!(clean["submodules"][0]["scope"], "checked");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let inaccessible = sub.join("private");
        fs::create_dir(&inaccessible).unwrap();
        fs::write(inaccessible.join("new"), "new").unwrap();
        fs::set_permissions(&inaccessible, fs::Permissions::from_mode(0)).unwrap();
        let denied = fs::read_dir(&inaccessible).is_err();
        let checked = status(&parent, true).unwrap();
        fs::set_permissions(&inaccessible, fs::Permissions::from_mode(0o700)).unwrap();
        if denied {
            assert_eq!(checked["submodules"][0]["scope"], "unknown");
        }
        fs::remove_dir_all(&inaccessible).unwrap();
    }
    fs::write(sub.join("tracked"), "two").unwrap();
    fs::write(sub.join("new"), "new").unwrap();
    let dirty = status(&parent, true).unwrap();
    assert_eq!(dirty["submodules"][0]["tracked_modified"], true);
    assert_eq!(dirty["submodules"][0]["untracked"], true);
    fixture_git(&sub, &["add", "tracked"]);
    fixture_git(&sub, &["commit", "-qm", "second"]);
    fixture_git(&parent, &["add", "sub"]);
    fs::write(sub.join("tracked"), "three").unwrap();
    fs::write(parent.join("ordinary"), "ordinary").unwrap();
    let before = fs::read(parent.join(".git/index")).unwrap();
    let result = status(&parent, true).unwrap();
    assert_eq!(before, fs::read(parent.join(".git/index")).unwrap());
    let groups = result["changelists"].as_array().unwrap();
    assert!(groups.iter().any(|g| {
        g["id"] == "staged"
            && g["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["path"] == "sub")
    }));
    assert!(groups.iter().any(|g| {
        g["id"] == "worktree"
            && g["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["path"] == "sub")
    }));
    assert!(groups.iter().any(|g| {
        g["id"] == "worktree"
            && g["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["path"] == "ordinary")
    }));
    assert_eq!(result["submodules"][0]["pointer_changed"], true);
    assert_eq!(result["submodules"][0]["tracked_modified"], true);
    assert_eq!(result["submodules"][0]["untracked"], true);
    let gitfile = sub.join(".git");
    let gitfile_contents = fs::read(&gitfile).unwrap();
    fs::write(
        &gitfile,
        "gitdir: /nonexistent/kiana-test
",
    )
    .unwrap();
    let unreadable = status(&parent, true).unwrap();
    assert_eq!(unreadable["submodules"][0]["scope"], "unknown");
    assert!(
        unreadable["changelists"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == "staged"
                && g["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["path"] == "sub"))
    );
    fs::write(&gitfile, gitfile_contents).unwrap();
    fixture_git(&sub, &["reset", "--hard", "-q"]);
    fs::remove_file(sub.join("new")).unwrap();
    fixture_git(&parent, &["submodule", "deinit", "-f", "--", "sub"]);
    let uninitialized = status(&parent, true).unwrap();
    assert_eq!(uninitialized["submodules"][0]["scope"], "unknown");
}

#[test]
fn git_endpoints_read_a_branch_ignored_paths_and_untracked_hunks() {
    let directory = TempDir::new();
    // Match Space::open_with_trust rather than passing tempfile's raw path.
    let canonical_root = directory.path().canonicalize().unwrap();
    let root = canonical_root.as_path();
    fs::create_dir_all(root.join(".git/objects")).unwrap();
    fs::create_dir_all(root.join(".git/refs/heads")).unwrap();
    fs::write(root.join(".git/HEAD"), "ref: refs/heads/fixture\n").unwrap();
    fs::write(
        root.join(".git/config"),
        "[core]\nrepositoryformatversion = 0\n",
    )
    .unwrap();
    fs::write(root.join(".gitignore"), "*.tmp\n").unwrap();
    fs::create_dir_all(root.join("src/nested")).unwrap();
    fs::write(root.join("src/nested/source + file.rs"), "one\ntwo\n").unwrap();
    fs::write(root.join("src/file.tmp"), "ignored").unwrap();

    assert_eq!(metadata(root), (Some("fixture".to_owned()), false));
    let facts = facts(root, true).unwrap();
    assert_eq!(facts.labels["src/nested/source + file.rs"], "untracked");
    assert!(facts.ignored.contains("src/file.tmp"));
    let diff = diff(root, Some("group=tree")).unwrap();
    let group = diff["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["title"] == "src/nested")
        .unwrap();
    let file = &group["files"][0];
    assert_eq!(file["path"], "src/nested/source + file.rs");
    assert_eq!(file["additions"], 2);
    assert_eq!(file["hunks"][0]["old_start"], 0);
    assert_eq!(file["hunks"][0]["new_lines"], 2);
}
