use super::*;

#[test]
fn scoped_policy_remaps_unreadable_paths_to_worktree_root() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let worktree = temp.path().join("worktree");
    std::fs::create_dir_all(source.join("secrets")).unwrap();
    std::fs::create_dir_all(worktree.join("secrets")).unwrap();
    let source = std::fs::canonicalize(&source).unwrap();
    let worktree = std::fs::canonicalize(&worktree).unwrap();

    let parent_sandbox =
        SandboxPolicy::workspace_write(&source).with_unreadable_paths(vec![source.join("secrets")]);
    let parent_policy = ExecutionPolicy::new(parent_sandbox, &source);

    let mapped = scoped_policy(
        &parent_policy,
        &[&source],
        &worktree,
        vec![worktree.clone()],
    );
    let unreadable = mapped.unreadable_paths();
    assert!(unreadable.contains(&source.join("secrets")));
    assert!(unreadable.contains(&worktree.join("secrets")));

    let worker_policy = ExecutionPolicy::new(mapped, &worktree);
    assert!(
        !worker_policy
            .resolve(
                "read",
                &ToolInput::FileRead {
                    paths: &[worktree.join("secrets/key.txt")],
                },
            )
            .is_allowed()
    );
    assert!(
        worker_policy
            .resolve(
                "read",
                &ToolInput::FileRead {
                    paths: &[worktree.join("README.md")],
                },
            )
            .is_allowed()
    );
}

#[test]
fn subdirectory_cannot_stand_in_for_the_project_root() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let child = project.join("child");
    std::fs::create_dir_all(&child).unwrap();
    let project = project.canonicalize().unwrap();
    let sources = source_roots(&project, &child);
    assert_eq!(sources, vec![project.as_path()]);
    let other = temp.path().join("other");
    std::fs::create_dir(&other).unwrap();
    assert_eq!(source_roots(&project, &other), sources);
    assert_eq!(
        source_roots(&project, &temp.path().join("missing")),
        sources
    );
}

#[cfg(windows)]
#[test]
fn windows_fleet_maps_both_spellings_without_widening_access() {
    use kiana_policy::{PermissionPolicy, PermissionRule, RuleDecision};
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("原项目 with spaces");
    let worktree = temp.path().join("worktree");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    let git = project.canonicalize().unwrap();
    let parent = kiana_core::workspace_path::for_session(git.clone());
    assert_ne!(git, parent);
    let sources = source_roots(&git, &parent);
    assert_eq!(sources, [git.as_path(), parent.as_path()]);

    let sandbox = SandboxPolicy::workspace_write(parent.join("src"))
        .with_read_only_subpaths(vec![parent.join("src/pinned"), git.join("src/config")])
        .with_unreadable_paths(vec![parent.join("private")]);
    let execution = ExecutionPolicy::new(sandbox, &parent);
    let mapped = scoped_policy(&execution, &sources, &worktree, vec![worktree.clone()]);
    assert_eq!(mapped.writable_roots(), [worktree.join("src")]);
    assert!(
        mapped
            .read_only_subpaths()
            .contains(&worktree.join("src/pinned"))
    );
    assert!(
        mapped
            .read_only_subpaths()
            .contains(&worktree.join("src/config"))
    );
    assert!(
        mapped
            .unreadable_paths()
            .contains(&worktree.join("private"))
    );
    assert!(
        scoped_policy(
            &execution,
            &sources,
            &worktree,
            vec![worktree.join("other")]
        )
        .writable_roots()
        .is_empty()
    );

    let mut policy = PermissionPolicy::new(PermissionMode::Workspace, &parent);
    let fixtures = [
        (&parent, "denied", RuleDecision::Deny),
        (&git, "confirm", RuleDecision::Ask),
        (&parent, "allowed", RuleDecision::Allow),
    ];
    for (base, name, decision) in fixtures {
        policy.rules.push(PermissionRule::PathPrefix {
            prefix: base.join(name),
            actions: None,
            decision,
            reason: None,
        });
    }
    crate::subagent::runtime::bind_permission_roots(&mut policy, &sources, &worktree);
    for (_, name, expected) in fixtures {
        assert_eq!(
            policy.rules.iter().any(|rule| matches!(rule,
                PermissionRule::PathPrefix {prefix, decision, ..}
                    if prefix == &worktree.join(name) && *decision == expected
            )),
            expected != RuleDecision::Allow
        );
    }
}
