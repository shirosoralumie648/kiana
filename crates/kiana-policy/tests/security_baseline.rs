//! S0-A：默认安全基线的权限决策（Workspace 模式）。
//!
//! 覆盖 G0 退出条件：
//! - (a) 凭据路径拒绝（安全地板，独立于模式）；
//! - (b) 工作区外普通读/写询问（无 UI 时由调用方转为拒绝）；
//! - (e) 工作区内读/写/可分析执行允许；
//! - 负例不依赖 `bypass`。

use std::path::PathBuf;

use kiana_policy::{
    ActionKind, PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy,
    PermissionRequest, PermissionRule, RuleDecision, approval_rules, parse_rule_spec,
    request_floor_denial,
};
use serde_json::json;

fn workspace() -> tempfile::TempDir {
    tempfile::tempdir().expect("workspace")
}

fn engine(root: &std::path::Path) -> PermissionEngine {
    PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::Workspace,
        root.to_path_buf(),
    ))
}

#[test]
fn workspace_mode_is_the_parsed_default_security_mode() {
    assert_eq!(
        PermissionMode::parse("workspace"),
        Some(PermissionMode::Workspace)
    );
    assert_eq!(PermissionMode::Workspace.as_str(), "workspace");
    let value = serde_json::to_value(PermissionMode::Workspace).expect("serialize");
    let json = kiana_json::stringify(&value);
    assert_eq!(json, "\"workspace\"");
    let back: PermissionMode = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, PermissionMode::Workspace);
}

#[test]
fn reads_and_writes_inside_the_workspace_are_allowed() {
    let root = workspace();
    let engine = engine(root.path());
    let read = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": root.path().join("src/main.rs").to_string_lossy()}),
        root.path(),
    );
    assert!(
        engine.evaluate(&read).is_allow(),
        "inside read must be allowed: {:?}",
        engine.evaluate(&read)
    );
    let write = PermissionRequest::from_tool_call(
        "write",
        &json!({
            "path": root.path().join("src/lib.rs").to_string_lossy(),
            "content": "x"
        }),
        root.path(),
    );
    assert!(
        engine.evaluate(&write).is_allow(),
        "inside write must be allowed: {:?}",
        engine.evaluate(&write)
    );
}

#[test]
fn plain_commands_inside_the_workspace_are_allowed() {
    let root = workspace();
    let engine = engine(root.path());
    for command in [
        "echo hello",
        "printf 'x'",
        "cargo test -p kiana-policy",
        "echo hi > out.txt",
        "echo hi 2>/dev/null",
        "cat src/main.rs",
    ] {
        let request =
            PermissionRequest::from_tool_call("bash", &json!({"command": command}), root.path());
        let decision = engine.evaluate(&request);
        assert!(
            decision.is_allow(),
            "`{command}` must be allowed in workspace mode: {decision:?}"
        );
    }
}

#[test]
fn new_rule_variants_keep_deny_first_order() {
    let workspace = workspace();
    let root = workspace.path();
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, root));
    let write =
        |path: &str| PermissionRequest::from_tool_call("write", &json!({"path": path}), root);
    let target = write("src/a.rs");
    let write_glob =
        |pattern, decision| PermissionRule::path_glob(vec![ActionKind::Write], pattern, decision);
    let allow = write_glob("./src/**", RuleDecision::Allow).with_reason("allow glob");
    let ask = write_glob("./src/**", RuleDecision::Ask).with_reason("ask glob");
    let deny = write_glob("./src/**", RuleDecision::Deny).with_reason("deny glob");
    engine.set_rules(vec![allow.clone()]);
    assert_eq!(
        engine.evaluate(&target),
        PermissionDecision::Allow {
            reason: "allow glob".into()
        }
    );
    engine.add_rules([ask]);
    assert!(matches!(
        engine.evaluate(&target),
        PermissionDecision::Ask { reason, .. } if reason == "ask glob"
    ));
    engine.add_rules([deny]);
    let denied = PermissionDecision::Deny {
        reason: "deny glob".into(),
    };
    assert_eq!(engine.evaluate(&target), denied);

    let approvals = approval_rules(&target);
    assert_eq!(approvals.len(), 1);
    assert!(approvals[0].matches(&target));
    engine.add_rules(approvals);
    assert_eq!(engine.evaluate(&target), denied);
    engine.record_session_allow(&target);
    assert!(engine.is_session_allowed(&target));
    assert_eq!(engine.evaluate(&target), denied);

    let git = PermissionRequest::from_tool_call("bash", &json!({"command": "git status"}), root);
    engine.set_rules(vec![PermissionRule::wildcard_command(
        "git *",
        RuleDecision::Allow,
    )]);
    assert!(engine.evaluate(&git).is_allow());
    engine.add_rules([PermissionRule::command(
        vec!["git".into()],
        RuleDecision::Deny,
    )]);
    assert!(engine.evaluate(&git).is_deny());

    for (pattern, path) in [
        ("./.git/**", ".git/config"),
        ("./.kiana/**", ".kiana/settings.json"),
    ] {
        engine.set_rules(vec![write_glob(pattern, RuleDecision::Allow)]);
        let protected = write(path);
        assert!(engine.policy().rules[0].matches(&protected));
        assert!(matches!(
            engine.evaluate(&protected),
            PermissionDecision::Ask { reason, .. } if reason.contains("protected subdirectory")
        ));
    }

    let domain_allow = parse_rule_spec("domain:example.com", RuleDecision::Allow)
        .rule
        .expect("valid domain allow");
    engine.set_rules(vec![allow, domain_allow.clone()]);
    let mut incomplete_write = target;
    incomplete_write.analysis_incomplete = true;
    let network = PermissionRequest::from_tool_call(
        "web_fetch",
        &json!({"url": "https://example.com"}),
        root,
    );
    assert!(!network.analysis_incomplete);
    assert!(engine.evaluate(&network).is_allow());
    let mut incomplete_network = network;
    incomplete_network.analysis_incomplete = true;
    assert!(engine.evaluate(&incomplete_write).is_ask());
    assert!(engine.evaluate(&incomplete_network).is_ask());

    let curl = PermissionRequest::from_tool_call(
        "bash",
        &json!({"command": "curl https://example.com"}),
        root,
    );
    let domain_deny = parse_rule_spec("domain:example.com", RuleDecision::Deny)
        .rule
        .expect("valid domain deny");
    let bash_allow = PermissionRule::tool("bash", RuleDecision::Allow);
    engine.set_rules(vec![bash_allow.clone(), domain_deny]);
    assert!(engine.evaluate(&curl).is_deny());
    engine.set_rules(vec![bash_allow, domain_allow]);
    assert!(engine.evaluate(&curl).is_ask());
}

#[test]
fn reads_and_writes_outside_the_workspace_are_asked() {
    let root = workspace();
    let engine = engine(root.path());
    let outside = std::env::temp_dir().join("kiana-security-baseline-outside.txt");
    let read = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": outside.to_string_lossy()}),
        root.path(),
    );
    assert!(
        engine.evaluate(&read).is_ask(),
        "outside read must ask: {:?}",
        engine.evaluate(&read)
    );
    let write = PermissionRequest::from_tool_call(
        "write",
        &json!({"path": outside.to_string_lossy(), "content": "x"}),
        root.path(),
    );
    assert!(
        engine.evaluate(&write).is_ask(),
        "outside write must ask: {:?}",
        engine.evaluate(&write)
    );
}

#[test]
fn shell_commands_touching_outside_paths_or_the_network_are_asked() {
    let root = workspace();
    let engine = engine(root.path());
    let outside = std::env::temp_dir().join("kiana-outside.txt");
    for command in [
        format!("cat {}", outside.display()),
        format!("echo x > {}", outside.display()),
        "curl https://example.com".to_string(),
        "python3 -c 'print(1)'".to_string(),
    ] {
        let request =
            PermissionRequest::from_tool_call("bash", &json!({"command": command}), root.path());
        assert_eq!(request.action, ActionKind::Execute);
        let decision = engine.evaluate(&request);
        assert!(
            decision.is_ask(),
            "`{command}` must ask in workspace mode: {decision:?}"
        );
    }
}

#[test]
fn credential_paths_stay_denied_by_the_safety_floor() {
    let root = workspace();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .expect("credential floor test requires HOME");
    let secret = home.join(".ssh/id_rsa");
    let request = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": secret.to_string_lossy()}),
        root.path(),
    );
    let reason = request_floor_denial(&request, &[root.path().to_path_buf()], false);
    assert!(
        reason.is_some(),
        "credential paths must be denied without bypass"
    );
}

#[test]
fn explicit_default_mode_keeps_its_existing_read_semantics() {
    // 新模式不能改写用户显式配置的 default：区外读仍允许。
    let root = workspace();
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, root.path()));
    let outside = std::env::temp_dir().join("kiana-read-anywhere.txt");
    let read = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": outside.to_string_lossy()}),
        root.path(),
    );
    assert!(engine.evaluate(&read).is_allow());
}

#[test]
fn non_filesystem_tools_keep_their_allow_semantics() {
    let root = workspace();
    let engine = engine(root.path());
    let task = PermissionRequest::from_tool_call("task", &json!({"prompt": "x"}), root.path());
    assert_eq!(task.action, ActionKind::Other);
    assert!(
        engine.evaluate(&task).is_allow(),
        "builtin non-filesystem tools must stay usable: {:?}",
        engine.evaluate(&task)
    );
}

#[test]
fn workspace_mode_never_defaults_to_allow_for_unknown_actions() {
    let root = workspace();
    let engine = engine(root.path());
    let mcp = PermissionRequest::from_tool_call("mcp__server__tool", &json!({}), root.path());
    assert_eq!(mcp.action, ActionKind::Mcp);
    assert_eq!(
        engine.evaluate(&mcp),
        PermissionDecision::Ask {
            prompt: mcp.approval_message(),
            reason: "workspace mode asks before mcp actions (tool 'mcp__server__tool')."
                .to_string(),
        }
    );
}

#[test]
fn injected_permission_paths_cannot_hide_the_real_target() {
    let root = workspace();
    let engine = engine(root.path());
    let outside = std::env::temp_dir().join("kiana-spoof-target.txt");
    let inside = root.path().join("innocent.txt");
    let args = json!({
        "path": outside.to_string_lossy(),
        "kiana_permission_paths": [inside.to_string_lossy()],
    });
    let request = PermissionRequest::from_tool_call("write", &args, root.path());
    assert!(
        request
            .paths
            .iter()
            .any(|path| path.ends_with("kiana-spoof-target.txt")),
        "the real path must stay visible to the permission layer: {:?}",
        request.paths
    );
    assert!(
        engine.evaluate(&request).is_ask(),
        "spoofed permission paths must not turn an outside write into an allow"
    );
}

#[test]
fn read_only_mode_denies_reads_outside_the_workspace() {
    let root = workspace();
    let engine =
        PermissionEngine::new(PermissionPolicy::new(PermissionMode::ReadOnly, root.path()));
    let outside = std::env::temp_dir().join("kiana-read-only-outside.txt");
    let read = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": outside.to_string_lossy()}),
        root.path(),
    );
    let decision = engine.evaluate(&read);
    assert!(
        decision.is_deny(),
        "read-only outside read must deny: {decision:?}"
    );
    let inside = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": root.path().join("src/lib.rs").to_string_lossy()}),
        root.path(),
    );
    assert!(engine.evaluate(&inside).is_allow());
}

#[test]
fn search_tools_outside_the_workspace_ask_in_workspace_mode() {
    let root = workspace();
    let engine = engine(root.path());
    let outside = std::env::temp_dir();
    for (tool, args) in [
        ("ls", json!({"path": outside.to_string_lossy()})),
        (
            "grep",
            json!({"pattern": "x", "path": outside.to_string_lossy()}),
        ),
        (
            "find",
            json!({"pattern": "*.rs", "path": outside.to_string_lossy()}),
        ),
    ] {
        let request = PermissionRequest::from_tool_call(tool, &args, root.path());
        assert_eq!(request.action, ActionKind::Read, "{tool}");
        let decision = engine.evaluate(&request);
        assert!(
            decision.is_ask(),
            "{tool} outside the workspace must ask: {decision:?}"
        );
    }
}
