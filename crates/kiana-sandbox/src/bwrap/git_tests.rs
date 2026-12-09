use super::{SandboxPolicy, tests::args_for};

#[test]
fn git_worktree_writes_keep_hooks_and_config_read_only() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let git = root.join(".git");
    crate::git_worktree::tests::test_repository(&git);
    let policy = SandboxPolicy::workspace_write(&root).with_git_worktree_writes();
    let args = args_for(&policy, &root);
    let git_text = git.to_str().unwrap();
    let bound = args
        .windows(3)
        .position(|items| items == ["--bind", git_text, git_text])
        .unwrap();
    for protected in ["config", "hooks"] {
        let protected = git.join(protected);
        let path = protected.to_str().unwrap();
        let mounted = args
            .windows(3)
            .position(|items| items == ["--ro-bind", path, path])
            .unwrap();
        assert!(mounted > bound);
    }
    assert!(
        !args
            .windows(3)
            .any(|items| items == ["--ro-bind", git_text, git_text])
    );
}

#[tokio::test]
async fn live_git_metadata_writes_keep_config_and_hooks_read_only() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let git = root.join(".git");
    crate::git_worktree::tests::test_repository(&git);
    // This test exercises filesystem mounts only, including on runners that
    // permit user namespaces while filtering network namespace setup.
    let policy = SandboxPolicy::workspace_write(&root)
        .with_git_worktree_writes()
        .with_network_access(true);
    let Ok(manager) =
        crate::SandboxManager::with_type(crate::SandboxType::LinuxBubblewrap, policy, &root)
    else {
        return;
    };
    let script = "set -eu
        printf staged > .git/index.lock
        /bin/mv .git/index.lock .git/index
        /bin/mkdir -p .git/worktrees/job
        if (printf poison > .git/config) 2>/dev/null; then exit 91; fi
        if (printf poison > .git/hooks/post-checkout) 2>/dev/null; then exit 92; fi";
    let status = manager
        .spawn(
            "/bin/sh",
            &["-c".into(), script.into()],
            &crate::SpawnOptions::default(),
        )
        .unwrap()
        .wait()
        .await
        .unwrap();
    assert!(status.success(), "{status}");
    assert_eq!(
        std::fs::read_to_string(git.join("index")).unwrap(),
        "staged"
    );
    assert!(git.join("worktrees/job").is_dir());
    assert!(!git.join("hooks/post-checkout").exists());
    assert!(
        std::fs::read_to_string(git.join("config"))
            .unwrap()
            .starts_with("[core]")
    );
}

#[test]
fn workspace_write_protects_subpaths_that_do_not_exist_yet() {
    let root = tempfile::TempDir::new().expect("tempdir");
    let policy = SandboxPolicy::workspace_write(root.path()).with_network_access(true);
    let git = root.path().join(".git");
    let args = args_for(&policy, root.path());
    let git_text = git.to_str().unwrap();
    assert!(
        args.windows(4)
            .any(|w| w == ["--tmpfs", git_text, "--remount-ro", git_text]),
        "不存在的 .git 也要用只读 tmpfs 占位：{args:?}"
    );
}
