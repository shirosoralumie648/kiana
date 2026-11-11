//! SEC-01：扩展/SDK 工具与网络工具在默认 Workspace 模式下必须显式审批。
//!
//! `builtin=false` 的工具由扩展注册（部署、远程 API、网络访问），不能仅凭
//! workspace 模式免审；内建非文件工具（task 等）保持既有放行语义。

use kiana_permissions::{
    ActionKind, PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy,
    PermissionRequest, PermissionRule, RuleDecision,
};
use serde_json::json;

fn engine() -> (PermissionEngine, tempfile::TempDir) {
    let cwd = tempfile::tempdir().expect("cwd");
    let policy = PermissionPolicy::new(PermissionMode::Workspace, cwd.path());
    (PermissionEngine::new(policy), cwd)
}

fn request(tool: &str, builtin: bool, cwd: &std::path::Path) -> PermissionRequest {
    PermissionRequest::from_tool_call_with(tool, &json!({ "path": "artifact.txt" }), cwd, builtin)
}

#[test]
fn extension_tools_ask_in_workspace_mode() {
    let (engine, cwd) = engine();
    for tool in [
        "fixture_tool",
        "plugin:ci:deploy",
        "read_mcp_resource",
        "list_mcp_resources",
    ] {
        let decision = engine.evaluate(&request(tool, false, cwd.path()));
        assert!(
            matches!(decision, PermissionDecision::Ask { .. }),
            "{tool} must ask, got {decision:?}"
        );
    }
}

#[test]
fn builtin_non_filesystem_tools_keep_the_workspace_allow() {
    let (engine, cwd) = engine();
    let decision = engine.evaluate(&request("task", true, cwd.path()));
    assert!(decision.is_allow(), "{decision:?}");
}

#[test]
fn web_tools_are_classified_as_network_and_ask() {
    let (engine, cwd) = engine();
    for tool in ["web_fetch", "web_search"] {
        let request = request(tool, false, cwd.path());
        assert_eq!(request.action, ActionKind::Network, "{tool}");
        let decision = engine.evaluate(&request);
        assert!(
            matches!(decision, PermissionDecision::Ask { .. }),
            "{tool} must ask, got {decision:?}"
        );
    }
}

#[test]
fn explicit_deny_still_wins_for_extension_tools() {
    let cwd = tempfile::tempdir().expect("cwd");
    let policy = PermissionPolicy::new(PermissionMode::Workspace, cwd.path())
        .with_rule(PermissionRule::tool("plugin:ci:deploy", RuleDecision::Deny));
    let engine = PermissionEngine::new(policy);
    let decision = engine.evaluate(&request("plugin:ci:deploy", false, cwd.path()));
    assert!(decision.is_deny(), "{decision:?}");
}
