use std::process::Command;

use serde_json::json;

use super::*;
use crate::agent_definition::{AgentDefinitionSource, parse_markdown_definition};
use crate::subagent::{IsolationMode, IsolationOptions, SubagentRuntime, SubagentRuntimeOptions};

fn parent(cwd: &Path) -> SubagentParentContext {
    let cwd_str = cwd.to_str().unwrap();
    let pool = ToolPool::new([
        create_write_tool(cwd_str, None),
        create_bash_tool(cwd_str, None),
    ]);
    let mut parent = SubagentParentContext::new("sandbox-fixture", cwd, pool);
    parent.sandbox_snapshot = Some(SandboxSnapshot {
        execution: ExecutionPolicy::new(SandboxPolicy::workspace_write(cwd), cwd),
        launch: SandboxLaunchConfig::default(),
        shell_blocked: false,
        parent_source_cwd: cwd.into(),
        tools: ToolsOptions::default(),
        apply_patch: ApplyPatchToolOptions::default(),
        output_budget: None,
        background_manager: None,
    });
    parent
}

fn definition() -> crate::agent_definition::AgentDefinition {
    parse_markdown_definition(
        "---\ndescription: sandbox fixture\n---\nfixture",
        "sandbox-fixture",
        AgentDefinitionSource::Project,
        None,
    )
    .unwrap()
}

#[tokio::test]
async fn worktree_rebinds_file_tools_shell_and_space_confinement() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().canonicalize().unwrap().join("project");
    std::fs::create_dir(&cwd).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "fixture",
        ],
    ] {
        let output = Command::new("git")
            .current_dir(&cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let mut parent = parent(&cwd);
    parent.confinement = Some(WorkspaceConfinement::new(cwd.clone()));
    let runtime = SubagentRuntime::prepare(
        definition(),
        parent,
        SubagentRuntimeOptions {
            isolation: Some(IsolationMode::Worktree),
            isolation_options: IsolationOptions {
                state_dir: Some(temp.path().join("state")),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    let child = runtime.parent();
    let snapshot = child.sandbox_snapshot.as_ref().unwrap();
    let mode = runtime.permission_context().mode();
    let (_, manager) = snapshot.bind(child, mode, true);
    assert_ne!(child.cwd, cwd);
    assert_eq!(manager.cwd(), child.cwd);
    assert_eq!(manager.policy().writable_roots(), [child.cwd.clone()]);
    let mut restricted = snapshot.clone();
    restricted.execution = ExecutionPolicy::new(
        SandboxPolicy::workspace_write(&cwd).with_unreadable_paths(vec![cwd.join("denied-read")]),
        &cwd,
    );
    let (execution, _) = restricted.bind(child, mode, true);
    assert!(!read_allowed(&execution, &child.cwd.join("denied-read")));
    runtime
        .dispatch_tool(
            "inside",
            "write",
            json!({"path": "written.txt", "content": "fixture"}),
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(child.cwd.join("written.txt")).unwrap(),
        "fixture"
    );
    let denied = runtime
        .dispatch_tool(
            "outside",
            "write",
            json!({
                "path": cwd.join("written.txt"), "content": "fixture"
            }),
        )
        .await
        .unwrap_err();
    assert!(denied.to_string().contains("authorized Space"));
    assert!(!cwd.join("written.txt").exists());

    if manager.is_available() {
        let pwd = runtime
            .dispatch_tool("shell", "bash", json!({"command": "pwd"}))
            .await
            .unwrap();
        let output = crate::continuity::tool_result_text(&pwd.content);
        assert!(output.contains(child.cwd.to_str().unwrap()), "{output}");
    }
}

#[tokio::test]
async fn read_only_child_rebinds_a_writable_parents_shell() {
    let temp = tempfile::tempdir().unwrap();
    let mut definition = definition();
    definition.permission_mode = Some(PermissionMode::ReadOnly);
    let runtime = SubagentRuntime::prepare(
        definition,
        parent(temp.path()),
        SubagentRuntimeOptions::default(),
    )
    .unwrap();
    let child = runtime.parent();
    let effective_mode = runtime.permission_context().mode();
    assert_eq!(effective_mode, PermissionMode::ReadOnly);
    let (execution, manager) =
        child
            .sandbox_snapshot
            .as_ref()
            .unwrap()
            .bind(child, effective_mode, false);
    assert_eq!(manager.policy().label(), "read-only");
    assert!(
        execution
            .check_write_path(&temp.path().join("new.txt"))
            .is_err()
    );
    assert!(manager.policy().writable_roots().is_empty());
    let bash = runtime.tool_pool().get("bash").unwrap();
    let result = bash
        .execute
        .execute(
            "write-in-read-only",
            json!({"command": "echo fixture > new.txt"}),
            None,
            None,
        )
        .await;
    assert!(!temp.path().join("new.txt").exists(), "{result:?}");
}

#[test]
fn merge_check_sandbox_rebinds_writable_root_and_unreadable_paths() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let source = base.join("project");
    let merged = base.join("merged");
    std::fs::create_dir_all(source.join("secret")).unwrap();
    std::fs::create_dir_all(merged.join("secret")).unwrap();
    let mut snapshot = parent(&source).sandbox_snapshot.unwrap();
    snapshot.execution = ExecutionPolicy::new(
        SandboxPolicy::workspace_write(&source).with_unreadable_paths(vec![source.join("secret")]),
        &source,
    );
    let manager = snapshot.bind_workspace_root(
        &source,
        &merged,
        PermissionMode::Workspace,
        PermissionMode::Workspace,
    );
    assert_eq!(manager.cwd(), merged.as_path());
    assert_eq!(manager.policy().writable_roots(), [merged.clone()]);
    let execution = manager.execution_policy();
    assert!(execution.check_write_path(&merged.join("ok.txt")).is_ok());
    assert!(
        execution
            .check_write_path(&source.join("outside.txt"))
            .is_err()
    );
    assert!(!read_allowed(&execution, &merged.join("secret")));
    assert!(!read_allowed(&execution, &merged.join("secret/file.txt")));
}

#[test]
fn bind_permission_root_remaps_deny_prefixes_and_keeps_allow_rules() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("project");
    let merged = temp.path().join("merged");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&merged).unwrap();
    let mut policy = PermissionPolicy::new(PermissionMode::Workspace, &source);
    policy.rules.push(PermissionRule::PathPrefix {
        prefix: source.join("secret"),
        actions: None,
        decision: RuleDecision::Deny,
        reason: Some("secret".to_string()),
    });
    policy.rules.push(PermissionRule::PathPrefix {
        prefix: source.join("allowed"),
        actions: None,
        decision: RuleDecision::Allow,
        reason: None,
    });
    bind_permission_root(&mut policy, &source, &merged);
    assert_eq!(policy.workspace_roots, vec![merged.clone()]);
    assert!(policy.rules.iter().any(|rule| matches!(
        rule,
        PermissionRule::PathPrefix { prefix, decision, .. }
            if *decision == RuleDecision::Deny && prefix == &merged.join("secret")
    )));
    assert!(!policy.rules.iter().any(|rule| matches!(
        rule,
        PermissionRule::PathPrefix { prefix, decision, .. }
            if *decision == RuleDecision::Allow && prefix == &merged.join("allowed")
    )));
    assert!(policy.rules.iter().any(|rule| matches!(
        rule,
        PermissionRule::PathPrefix { prefix, decision, .. }
            if *decision == RuleDecision::Allow && prefix == &source.join("allowed")
    )));
}
