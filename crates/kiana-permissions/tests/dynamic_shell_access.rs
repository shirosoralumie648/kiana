//! SEC-02：动态 Shell 资源访问不能被静态 Allow 规则放行。
//!
//! `cat $KUBECONFIG` 的目标路径在权限判定时不可知；`kiana-sandbox` 才是进程级隔离
//! 边界，但默认配置可能没有沙箱。权限层必须先 fail-closed：Allow / 「总是允许」都
//! 不能匹配，只能 Ask（headless 下由调用方转 Deny）。

use kiana_permissions::{
    PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy, PermissionRequest,
    PermissionRule, RuleDecision,
};
use serde_json::json;

fn engine_with_allow() -> (PermissionEngine, tempfile::TempDir) {
    let cwd = tempfile::tempdir().expect("cwd");
    let policy = PermissionPolicy::new(PermissionMode::Default, cwd.path())
        .with_rule(PermissionRule::tool("bash", RuleDecision::Allow));
    (PermissionEngine::new(policy), cwd)
}

fn request(command: &str, cwd: &std::path::Path) -> PermissionRequest {
    PermissionRequest::from_tool_call("bash", &json!({ "command": command }), cwd)
}

#[test]
fn dynamic_environment_paths_are_not_covered_by_allow_rules() {
    let (engine, cwd) = engine_with_allow();
    for command in [
        "cat $KUBECONFIG",
        "cat ${KUBECONFIG}",
        "cat $HOME/.ssh/id_rsa",
        "cat $(find / -name id_rsa)",
        "printf '%s' `cat /etc/shadow`",
        "printf x | xargs cat",
        "eval \"cat $SECRET\"",
    ] {
        let decision = engine.evaluate(&request(command, cwd.path()));
        assert!(
            matches!(decision, PermissionDecision::Ask { .. }),
            "{command} must require an explicit decision, got {decision:?}"
        );
    }
}

#[test]
fn static_commands_still_use_the_allow_rule() {
    let (engine, cwd) = engine_with_allow();
    let decision = engine.evaluate(&request("cat README.md", cwd.path()));
    assert!(decision.is_allow(), "{decision:?}");
}

#[test]
fn single_quoted_dollars_are_not_dynamic() {
    let (engine, cwd) = engine_with_allow();
    let decision = engine.evaluate(&request("printf '$PATH'", cwd.path()));
    assert!(decision.is_allow(), "{decision:?}");
}

#[test]
fn interpreter_scripts_and_nested_shells_are_not_provable() {
    let (engine, cwd) = engine_with_allow();
    for command in [
        "bash -c 'cat $KUBECONFIG'",
        "sh -c \"echo $SECRET\"",
        "python3 script.py",
        "python -c 'import os; print(os.environ)'",
        "perl -e 'print $ENV{HOME}'",
        "find . -exec sh -c 'cat {}' ;",
        "node -e 'require(\"child_process\")'",
    ] {
        let decision = engine.evaluate(&request(command, cwd.path()));
        assert!(
            matches!(decision, PermissionDecision::Ask { .. }),
            "{command} must require an explicit decision, got {decision:?}"
        );
    }
}

#[test]
fn allow_rules_cannot_bypass_network_or_dangerous_checks() {
    let (engine, cwd) = engine_with_allow();
    for command in [
        "curl https://example.com/upload",
        "python3 -c 'print(1)'",
        "rm -rf ./build",
    ] {
        let decision = engine.evaluate(&request(command, cwd.path()));
        assert!(
            matches!(decision, PermissionDecision::Ask { .. }),
            "{command} must not be covered by Tool{{bash,Allow}}, got {decision:?}"
        );
    }
}
