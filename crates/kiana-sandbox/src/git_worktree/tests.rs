use super::*;

pub(crate) fn test_repository(directory: &Path) {
    for child in ["hooks", "objects/info", "refs/heads", "logs"] {
        fs::create_dir_all(directory.join(child)).unwrap();
    }
    fs::write(directory.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        directory.join("config"),
        "[core]\n\trepositoryformatversion = 0\n",
    )
    .unwrap();
}

#[test]
fn an_existing_git_layout_must_be_explicitly_enabled() {
    let workspace = tempfile::tempdir().unwrap();
    let workspace = workspace.path().canonicalize().unwrap();
    let git = workspace.join(".git");
    test_repository(&git);
    let policy = SandboxPolicy::workspace_write(&workspace);
    assert!(access(&policy, &workspace).writable.is_empty());
    let plan = access(&policy.with_git_worktree_writes(), &workspace);
    assert_eq!(plan.relaxed, BTreeSet::from_iter([git.clone()]));
    assert_eq!(plan.writable, BTreeSet::from_iter([git.clone()]));
    for path in ["hooks", "config", "objects/info"] {
        assert!(plan.read_only.contains(&git.join(path)));
    }
}

#[test]
fn a_linked_worktree_requires_a_reciprocal_marker_and_only_grants_git_data() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let main = root.join("main/.git");
    test_repository(&main);
    let worktree = root.join("worktree with spaces");
    fs::create_dir(&worktree).unwrap();
    let marker = worktree.join(".git");
    let admin = main.join("worktrees/job");
    fs::create_dir_all(&admin).unwrap();
    fs::write(admin.join("HEAD"), "ref: refs/heads/job\n").unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    fs::write(&marker, "gitdir: ../main/.git/worktrees/job\n").unwrap();
    let policy = SandboxPolicy::workspace_write(&worktree).with_git_worktree_writes();
    assert!(access(&policy, &worktree).writable.is_empty());
    fs::write(admin.join("gitdir"), marker.to_str().unwrap()).unwrap();

    let plan = access(&policy, &worktree);
    assert_eq!(
        plan.writable,
        BTreeSet::from_iter([
            admin.clone(),
            main.join("objects"),
            main.join("refs"),
            main.join("logs")
        ]),
    );
    assert!(plan.relaxed.is_empty());
    assert!(plan.read_only.contains(&main.join("hooks")));
    assert!(plan.read_only.contains(&main.join("config")));
    assert!(plan.read_only.contains(&admin.join("gitdir")));
    assert!(plan.read_only.contains(&admin.join("commondir")));
    assert!(plan.read_only.contains(&marker));
}
