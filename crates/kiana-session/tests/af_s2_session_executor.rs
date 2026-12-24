use crate::common;

use std::{collections::BTreeSet, fs, path::Path, process::Command, rc::Rc};

use kiana_ai::providers::faux::{FauxModelDefinition, FauxResponseStep, faux_tool_call};
use kiana_ai::types::{ModelCost, StopReason};
use kiana_ai::utils::transcript::get_current_system_prompt;
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_resources::system_prompt::PromptMode;
use kiana_session::fleet::registry::RoleRegistry;
use kiana_session::fleet::{
    AgentStatus, Fleet, FleetAuthority, SessionFleetExecutor, SpawnRequest,
};
use kiana_session::role_charter::RoleCharterAuthority;
use kiana_session::subagent::{IsolationMode, ToolPermissionSet};
use serde_json::json;

#[tokio::test(flavor = "current_thread")]
async fn native_fleet_enforces_scope_and_inherits_parent_tool_rules() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions {
            initial_active_tool_names: Some(vec!["write".into()]),
            ..Default::default()
        }).await;
        harness.session.set_permission_mode(PermissionMode::Workspace);
        let workspace = harness.temp_dir.path();
        create_repository(workspace);
        let definitions = workspace.join(".kiana/agents");
        fs::create_dir_all(&definitions).unwrap();
        fs::write(definitions.join("writer.md"), "---\nid: writer\npermission_mode: workspace\nisolation: worktree\ntools: [write]\nwrite_scope: [allowed.txt, policy-blocked.txt]\n---\nFollow the edit request.\n").unwrap();
        harness.session.add_permission_rules([PermissionRule::PathPrefix {
            prefix: workspace.join("policy-blocked.txt"),
            actions: None,
            decision: RuleDecision::Deny,
            reason: Some("host policy test".into()),
        }]);
        let mut steps = Vec::new();
        for path in ["outside.txt", "policy-blocked.txt", "allowed.txt"] {
            let call = faux_tool_call("write", serde_json::from_value(json!({"path": path, "content": "approved content"})).unwrap());
            steps.push(common::faux_tool_response(call, StopReason::ToolUse));
        }
        steps.push(common::faux_text_response(r#"{"conclusion":"workspace verified","evidence_refs":[],"version_anchor":null,"unknowns_and_risks":[]}"#));
        harness.set_responses(steps);
        let fleet = Fleet::new(
            RoleRegistry::new(workspace, workspace.join("user-roles"), true),
            workspace,
            FleetAuthority {
                issuer: "test-session".into(),
                model: "inherit".into(),
                thinking: "off".into(),
                rules: RoleCharterAuthority {
                    tools: ToolPermissionSet::all(),
                    write_scope: vec!["**".into()],
                    permission_mode: PermissionMode::Workspace,
                    max_turns: Some(8),
                    max_tokens: None,
                    max_budget_usd: None,
                    verification_checks: BTreeSet::new(),
                },
            },
            Rc::new(SessionFleetExecutor::new(harness.session.clone())),
        );
        let worker = fleet.spawn(SpawnRequest::new("writer", "write the permitted file only")).await.unwrap();
        let state = tokio::time::timeout(std::time::Duration::from_secs(10), fleet.wait(worker)).await.unwrap().unwrap();
        let read = fleet.read(worker).unwrap();
        assert_eq!(state.status, AgentStatus::Completed, "{read:?}");
        assert_eq!(read.receipt.unwrap().conclusion, "workspace verified");
        assert!(state.tokens > 0);
        assert!(!workspace.join("allowed.txt").exists());
        let isolated = state.worktree.unwrap();
        assert!(!isolated.join("outside.txt").exists());
        assert!(!isolated.join("policy-blocked.txt").exists());
        assert_eq!(fs::read_to_string(isolated.join("allowed.txt")).unwrap(), "approved content");
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_11_agent_ultra_keeps_direct_assignment_and_precision_prompt() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions {
            initial_active_tool_names: Some(vec!["read".into(), "write".into()]),
            ..Default::default()
        }).await;
        harness.session.set_permission_mode(PermissionMode::Workspace);
        let workspace = harness.temp_dir.path();
        let target = workspace.join("parser.txt");
        let unrelated = workspace.join("renderer.txt");
        fs::write(&target, "inclusive bound\n").unwrap();
        fs::write(&unrelated, "no change\n").unwrap();
        let definitions = workspace.join(".kiana/agents");
        fs::create_dir_all(&definitions).unwrap();
        fs::write(definitions.join("target-editor.md"), "---\nid: target-editor\npermission_mode: workspace\nisolation: shared\ntools: [read, write]\nwrite_scope: [parser.txt]\n---\nApply the requested fix.\n").unwrap();
        let read = faux_tool_call("read", serde_json::from_value(json!({"path": "parser.txt"})).unwrap());
        let write = faux_tool_call("write", serde_json::from_value(json!({"path": "parser.txt", "content": "exclusive bound\n"})).unwrap());
        let FauxResponseStep::Message(read) = common::faux_tool_response(read, StopReason::ToolUse) else { unreachable!() };
        harness.set_responses(vec![
            FauxResponseStep::message_factory(move |input| {
                let read = read.clone();
                async move {
                    let prompt = get_current_system_prompt(&input.context.as_context().messages);
                    assert!(prompt.contains(PromptMode::AgentPrecision.contract()));
                    assert!(!prompt.contains(PromptMode::WorkMasterPm.contract()));
                    assert!(!prompt.contains(PromptMode::WorkSubPm.contract()));
                    read
                }
            }),
            common::faux_tool_response(write, StopReason::ToolUse),
            common::faux_text_response(r#"{"conclusion":"Corrected the boundary","evidence_refs":[],"version_anchor":null,"unknowns_and_risks":[]}"#),
        ]);
        let fleet = Fleet::new(
            RoleRegistry::new(workspace, workspace.join("user-roles"), true),
            workspace,
            FleetAuthority {
                issuer: "agent".into(),
                model: "inherit".into(),
                thinking: "ultra".into(),
                rules: RoleCharterAuthority {
                    tools: ToolPermissionSet::all(),
                    write_scope: vec!["**".into()],
                    permission_mode: PermissionMode::Workspace,
                    max_turns: Some(4),
                    max_tokens: None,
                    max_budget_usd: None,
                    verification_checks: BTreeSet::new(),
                },
            },
            Rc::new(SessionFleetExecutor::new(harness.session.clone())),
        );
        let mut request = SpawnRequest::new("target-editor", "Correct the off-by-one boundary in parser.txt only.");
        request.isolation = Some(IsolationMode::Shared);
        let worker = fleet.spawn(request).await.unwrap();
        let state = tokio::time::timeout(std::time::Duration::from_secs(10), fleet.wait(worker)).await.unwrap().unwrap();
        assert_eq!(state.status, AgentStatus::Completed, "{:?}", fleet.read(worker));
        assert!(state.worktree.is_none());
        assert_eq!(fleet.list().len(), 1);
        assert_eq!(fs::read_to_string(target).unwrap(), "exclusive bound\n");
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "no change\n");
        harness.cleanup();
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_04_native_work_budget_rejects_an_unaffordable_request_before_provider() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions {
            models: Some(vec![FauxModelDefinition {
                id: "priced-model".into(),
                context_window: Some(128_000),
                max_tokens: Some(8_192),
                cost: Some(ModelCost {
                    input: 5.0,
                    output: 5.0,
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![common::faux_text_response("Provider reached")]);
        let fleet = harness.session.work_fleet(FleetAuthority {
            issuer: "master-pm".into(),
            model: "inherit".into(),
            thinking: "off".into(),
            rules: RoleCharterAuthority {
                tools: ToolPermissionSet::all(),
                write_scope: Vec::new(),
                permission_mode: PermissionMode::ReadOnly,
                max_turns: Some(3),
                max_tokens: None,
                max_budget_usd: Some(5.0),
                verification_checks: BTreeSet::new(),
            },
        });
        let mut request = SpawnRequest::new("scout", "Read the frozen contract.");
        request.overrides.max_budget_usd = Some(0.01);
        let rejected = fleet.spawn(request).await.unwrap();
        let settled =
            tokio::time::timeout(std::time::Duration::from_secs(10), fleet.wait(rejected))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            settled.status,
            AgentStatus::Failed,
            "{:?}",
            fleet.read(rejected)
        );
        assert_eq!(harness.faux.state().call_count(), 0);

        let admitted = fleet
            .spawn(SpawnRequest::new("scout", "Read the frozen contract."))
            .await
            .unwrap();
        let settled =
            tokio::time::timeout(std::time::Duration::from_secs(10), fleet.wait(admitted))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            settled.status,
            AgentStatus::Completed,
            "{:?}",
            fleet.read(admitted)
        );
        assert_eq!(harness.faux.state().call_count(), 1);
        harness.cleanup();
    })
    .await;
}

fn create_repository(path: &Path) {
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=AF-S2 fixture",
                "-c",
                "user.email=fixture@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--quiet"]);
    fs::write(path.join("seed.txt"), "fleet fixture").unwrap();
    git(&["add", "seed.txt"]);
    git(&["commit", "--quiet", "-m", "test fixture"]);
}
