//! WP09-AC13 的权限门控与只读网络查询回归。

use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy, PermissionRequest,
    PermissionRule, ReadOnlyShellConfig, RuleDecision, approval_rules,
};
use serde_json::{Value, json};

#[test]
fn read_only_mode_enforces_the_gate_before_allow_rules() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::ReadOnly, workspace.path())
            .with_rule(PermissionRule::tool("*", RuleDecision::Allow)),
    );
    let evaluate = |tool, args: Value| {
        engine.evaluate(&PermissionRequest::from_tool_call(
            tool,
            &args,
            workspace.path(),
        ))
    };
    engine.set_read_only_shell_config(ReadOnlyShellConfig {
        enabled: false,
        ..ReadOnlyShellConfig::default()
    });
    for (tool, action, args) in [
        (
            "write",
            "write",
            json!({"path": "new.txt", "content": "new"}),
        ),
        (
            "edit",
            "write",
            json!({"path": "a.txt", "oldText": "a", "newText": "b"}),
        ),
        (
            "apply_patch",
            "write",
            json!({"patch": "*** Begin Patch\n*** Add File: x\n+x\n*** End Patch"}),
        ),
        ("mcp__fs__write", "mcp", json!({"path": "new.txt"})),
    ] {
        let request = PermissionRequest::from_tool_call(tool, &args, workspace.path());
        engine.add_rules(approval_rules(&request));
        engine.record_session_allow(&request);
        assert_eq!(
            engine.evaluate(&request),
            PermissionDecision::Deny {
                reason: format!(
                    "Permission mode 'read-only' does not allow {action} actions (tool '{tool}')."
                ),
            }
        );
    }
    for (tool, args) in [
        ("read", json!({"path": "a.txt"})),
        ("ls", json!({"path": "."})),
        ("grep", json!({"pattern": "needle", "path": "."})),
    ] {
        assert!(
            matches!(evaluate(tool, args), PermissionDecision::Allow { .. }),
            "{tool}"
        );
    }
    assert!(matches!(
        evaluate("read", json!({"path": outside.path().join("a.txt")})),
        PermissionDecision::Deny { reason } if reason.contains("target is outside")
    ));
    assert_eq!(
        evaluate("bash", json!({"command": "ls"})),
        PermissionDecision::Deny {
            reason: "bash command is not read-only: enabled_false".into()
        },
    );

    engine.set_read_only_shell_config(ReadOnlyShellConfig::default());
    for command in [
        "cat ~/.ssh/id_rsa",
        "head /etc/passwd",
        "tail /etc/passwd",
        "grep needle /etc/passwd",
        "rg needle /etc",
        "find /etc",
        "ls /etc",
        "sed -n 1p /etc/passwd",
    ] {
        assert!(
            matches!(
                evaluate("bash", json!({"command": command})),
                PermissionDecision::Deny { .. }
            ),
            "{command}"
        );
    }
    assert_eq!(
        evaluate("bash", json!({"command": "touch x"})),
        PermissionDecision::Deny {
            reason: "bash command is not read-only: not_allowlisted".into()
        },
    );
    assert!(matches!(
        evaluate("bash", json!({"command": "ls"})),
        PermissionDecision::Allow { .. }
    ));
}

#[test]
fn read_only_mode_allows_web_queries_subject_to_permission_rules() {
    let workspace = tempfile::tempdir().unwrap();
    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::ReadOnly,
        workspace.path(),
    ));
    let fetch = PermissionRequest::from_tool_call(
        "web_fetch",
        &json!({"url": "https://example.org/page"}),
        workspace.path(),
    );
    let search = PermissionRequest::from_tool_call(
        "web_search",
        &json!({"query": "query"}),
        workspace.path(),
    );
    for request in [&fetch, &search] {
        assert!(matches!(
            engine.evaluate(request),
            PermissionDecision::Allow { .. }
        ));
    }
    let extension_search =
        PermissionRequest::from_tool_call_with("web_search", &search.args, workspace.path(), false);
    assert!(matches!(
        engine.evaluate(&extension_search),
        PermissionDecision::Ask { .. }
    ));
    engine.add_rules([PermissionRule::tool("web_search", RuleDecision::Allow)]);
    assert!(matches!(
        engine.evaluate(&extension_search),
        PermissionDecision::Allow { .. }
    ));
    engine.add_rules([
        PermissionRule::domain("example.org", RuleDecision::Deny),
        PermissionRule::tool("web_search", RuleDecision::Ask),
    ]);
    assert!(matches!(
        engine.evaluate(&fetch),
        PermissionDecision::Deny { .. }
    ));
    assert!(matches!(
        engine.evaluate(&search),
        PermissionDecision::Ask { .. }
    ));
}

#[test]
fn built_in_plan_session_tools_are_allowed_in_each_supported_mode() {
    let workspace = tempfile::tempdir().unwrap();
    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::Default,
        workspace.path(),
    ));
    for mode in [
        PermissionMode::Default,
        PermissionMode::Workspace,
        PermissionMode::AcceptEdits,
        PermissionMode::ReadOnly,
    ] {
        engine.set_mode(mode);
        for tool in [
            "update_plan",
            "TodoWrite",
            "EnterPlanMode",
            "ExitPlanMode",
            "AskUserQuestion",
            "wait",
            "send_message_to_user",
        ] {
            let request = PermissionRequest::from_tool_call(tool, &json!({}), workspace.path());
            assert!(
                matches!(engine.evaluate(&request), PermissionDecision::Allow { .. }),
                "{mode} {tool}"
            );
        }
    }
    let impostor = PermissionRequest::from_tool_call_with(
        "EnterPlanMode",
        &json!({}),
        workspace.path(),
        false,
    );
    assert!(matches!(
        engine.evaluate(&impostor),
        PermissionDecision::Deny { .. }
    ));
}
