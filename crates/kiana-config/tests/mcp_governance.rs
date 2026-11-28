use std::fs;

use kiana_config::ConfigLayerSource::{Local, Managed, Project, User};
use kiana_config::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, McpApprovalState, McpGovernance,
    McpGovernancePaths, McpServerDecision, McpServerDecisionReason,
};
use serde_json::{Value, json};

fn governance(layers: impl IntoIterator<Item = (ConfigLayerSource, Value)>) -> McpGovernance {
    let mut config = ConfigLayers::new();
    for (source, value) in layers {
        config.push(ConfigLayer::new(source, value));
    }
    McpGovernance::from_layers(&config).expect("governance settings")
}

#[test]
fn approval_user_rejection_beats_local_approval() {
    let config = governance([
        (
            User,
            json!({"permissions": {"disabledMcpjsonServers": ["x"]}}),
        ),
        (
            Local,
            json!({"permissions": {
                "enabledMcpjsonServers": ["x"],
                "enableAllProjectMcpServers": true
            }}),
        ),
    ]);
    assert_eq!(config.approval_state("x"), McpApprovalState::Rejected);
}

#[test]
fn approval_local_enabled_server_is_approved() {
    let config = governance([(
        Local,
        json!({"permissions": {"enabledMcpjsonServers": ["x"]}}),
    )]);
    assert_eq!(config.approval_state("x"), McpApprovalState::Approved);
    assert_eq!(config.approval_state("y"), McpApprovalState::Pending);
}

#[test]
fn approval_local_enable_all_approves_unlisted_servers() {
    let config = governance([(
        Local,
        json!({"permissions": {"enableAllProjectMcpServers": true}}),
    )]);
    assert_eq!(config.approval_state("x"), McpApprovalState::Approved);
}

#[test]
fn approval_project_cannot_set_approval_state() {
    let config = governance([(
        Project,
        json!({"permissions": {
            "enabledMcpjsonServers": ["x"],
            "enableAllProjectMcpServers": true,
            "disabledMcpjsonServers": ["y"]
        }}),
    )]);
    assert_eq!(config.approval_state("x"), McpApprovalState::Pending);
    assert_eq!(config.approval_state("y"), McpApprovalState::Pending);
}

#[test]
fn approval_normalizes_hyphens_and_underscores() {
    let config = governance([(
        Local,
        json!({"permissions": {
            "enabledMcpjsonServers": ["x_y"],
            "disabledMcpjsonServers": ["z-w"]
        }}),
    )]);
    assert_eq!(config.approval_state("x-y"), McpApprovalState::Approved);
    assert_eq!(config.approval_state("z_w"), McpApprovalState::Rejected);
}

#[test]
fn approval_local_boolean_overrides_user_and_top_level_is_ignored() {
    let config = governance([
        (
            Local,
            json!({"permissions": {"enableAllProjectMcpServers": false}}),
        ),
        (
            User,
            json!({"permissions": {"enableAllProjectMcpServers": true}}),
        ),
    ]);
    assert_eq!(config.approval_state("x"), McpApprovalState::Pending);

    let config = governance([(Local, json!({"enableAllProjectMcpServers": true}))]);
    assert_eq!(config.approval_state("x"), McpApprovalState::Pending);
}

#[test]
fn policy_deny_beats_every_approval_path() {
    for permissions in [
        json!({"enableAllProjectMcpServers": true}),
        json!({"enabledMcpjsonServers": ["x"]}),
    ] {
        let config = governance([
            (Managed, json!({"deniedMcpServers": ["x"]})),
            (Local, json!({"permissions": permissions})),
        ]);
        let decision = config.decision("x", None, None);
        assert_eq!(decision.policy, McpServerDecision::Denied);
        assert_eq!(
            decision.reason,
            Some(McpServerDecisionReason::Rule("x".into()))
        );
        assert_eq!(decision.approval, McpApprovalState::Approved);
    }
}

#[test]
fn policy_fail_closed_empty_allowlist() {
    let config = governance([(Managed, json!({"allowedMcpServers": []}))]);
    let decision = config.decision("x", None, None);
    assert_eq!(decision.policy, McpServerDecision::Denied);
    let reason = decision.reason.expect("policy reason");
    assert_eq!(reason, McpServerDecisionReason::EmptyAllowlist);
    assert_eq!(reason.as_blocked_by(), "allowedMcpServers (empty)");
    assert_eq!(reason.to_string(), "allowedMcpServers (empty)");
}

#[test]
fn policy_fail_closed_unparsable_deny_list() {
    for value in [
        json!({"deniedMcpServers": "not-an-array"}),
        json!({"deniedMcpServers": ["listed", {"unknown": true}]}),
        json!({"deniedMcpServers": 42}),
        json!({"deniedMcpServers": [], "permissions": {"deniedMcpServers": "not-an-array"}}),
    ] {
        let config = governance([(Managed, value)]);
        let decision = config.decision("unlisted", None, None);
        assert_eq!(decision.policy, McpServerDecision::Denied);
        let reason = decision.reason.expect("policy reason");
        assert_eq!(reason, McpServerDecisionReason::UnparsableDenyList);
        assert_eq!(reason.as_blocked_by(), "deniedMcpServers (unparsable)");
        assert_eq!(reason.to_string(), "deniedMcpServers (unparsable)");
    }
}

#[test]
fn policy_conflict_denies_and_reports() {
    let config = governance([
        (Managed, json!({"allowedMcpServers": ["docs", "allowed"]})),
        (User, json!({"deniedMcpServers": ["docs"]})),
    ]);
    let decision = config.decision("docs", None, None);
    assert_eq!(decision.policy, McpServerDecision::Denied);
    assert_eq!(
        decision.reason,
        Some(McpServerDecisionReason::Rule("docs".into()))
    );
    assert_eq!(config.conflicts().len(), 1);
    assert_eq!(config.conflicts()[0].server, "docs");
    assert!(
        config
            .diagnostics()
            .iter()
            .any(|message| message.contains("docs"))
    );
    let allowed = config.decision("allowed", None, None);
    assert_eq!(allowed.policy, McpServerDecision::Allowed);
    assert_eq!(
        allowed.reason,
        Some(McpServerDecisionReason::Rule("allowed".into()))
    );
    let unlisted = config.decision("unlisted", None, None);
    assert_eq!(unlisted.policy, McpServerDecision::Denied);
    assert_eq!(
        unlisted.reason,
        Some(McpServerDecisionReason::NotInAllowlist)
    );
}

#[test]
fn load_with_paths_keeps_rejected_managed_deny_fail_closed() {
    let temp = tempfile::tempdir().expect("temp settings directory");
    let cwd = temp.path().join("project");
    fs::create_dir_all(cwd.join(".kiana")).unwrap();
    fs::write(
        cwd.join(".kiana/settings.json"),
        r#"{"permissions":{"enabledMcpjsonServers":["project-only"]}}"#,
    )
    .unwrap();
    fs::write(
        cwd.join(".kiana/settings.local.json"),
        r#"{"permissions":{"enabledMcpjsonServers":["local"]}}"#,
    )
    .unwrap();
    let paths = McpGovernancePaths {
        system_dir: temp.path().join("system"),
        managed_settings: temp.path().join("managed.json"),
        enterprise_settings: temp.path().join("enterprise.json"),
        user_settings: temp.path().join("user.json"),
    };
    fs::write(
        &paths.managed_settings,
        r#"{"deniedMcpServers":"not-an-array"}"#,
    )
    .unwrap();

    let config = McpGovernance::load_with_paths(&cwd, &paths).expect("load governance settings");
    assert_eq!(
        config.approval_state("project-only"),
        McpApprovalState::Pending
    );
    let decision = config.decision("local", None, None);
    assert_eq!(decision.approval, McpApprovalState::Approved);
    assert_eq!(decision.policy, McpServerDecision::Denied);
    assert_eq!(
        decision.reason,
        Some(McpServerDecisionReason::UnparsableDenyList)
    );
    assert!(
        config
            .diagnostics()
            .iter()
            .any(|message| message.contains("deniedMcpServers"))
    );
}
