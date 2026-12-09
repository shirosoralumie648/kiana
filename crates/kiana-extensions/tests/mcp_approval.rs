use std::fs;
use std::path::Path;
use std::time::Duration;

use kiana_config::settings::permissions::{local_settings_path, project_settings_path};
use kiana_config::{McpGovernance, McpGovernancePaths};
use kiana_core::mcp_servers::validate_mcp_server_config;
use kiana_ext_api::LocalBoxFuture;
use kiana_extensions::builtins::mcp::approval::{
    ApprovalPrompt, ProjectApprovalChoice, ProjectApprovalStatus, run_project_approvals,
};
use kiana_extensions::builtins::mcp::config::{McpServerEntry, McpServerScope};
use serde_json::{Value, json};

struct FakeApprovalPrompt {
    has_ui: bool,
    choice: ProjectApprovalChoice,
    asked: Vec<String>,
}

impl ApprovalPrompt for FakeApprovalPrompt {
    fn has_ui(&self) -> bool {
        self.has_ui
    }

    fn ask(&mut self, server: &str) -> LocalBoxFuture<'_, ProjectApprovalChoice> {
        self.asked.push(server.to_owned());
        let choice = self.choice;
        Box::pin(async move { choice })
    }
}

fn settings_paths(root: &Path) -> McpGovernancePaths {
    McpGovernancePaths {
        system_dir: root.join("system"),
        managed_settings: root.join("system/managed-settings.json"),
        enterprise_settings: root.join("system/enterprise-settings.json"),
        user_settings: root.join("agent/settings.json"),
    }
}

fn project_server(name: &str) -> McpServerEntry {
    McpServerEntry {
        name: name.to_owned(),
        config: validate_mcp_server_config(name, &json!({"command": "test-server"})).unwrap(),
        source: ".kiana/mcp.json".to_owned(),
        scope: Some(McpServerScope::Project),
        override_: None,
    }
}

fn write_settings(path: &Path, value: &Value) -> String {
    let text = kiana_json::js_object::stringify_pretty(value, 2);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, &text).unwrap();
    text
}

#[tokio::test]
async fn project_approval_writes_to_local_settings() {
    use ProjectApprovalChoice::{Approve, ApproveAll, Dismiss, Reject};
    use ProjectApprovalStatus::{Approved, Pending, Rejected};

    for (choice, expected_status, existing_mode) in [
        (Approve, Approved, None),
        (ApproveAll, Approved, Some(0o640)),
        (Reject, Rejected, Some(0o600)),
        (Dismiss, Pending, Some(0o600)),
        (Dismiss, Pending, None),
    ] {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path();
        let paths = settings_paths(cwd);
        let project = project_settings_path(cwd);
        let project_bytes = write_settings(
            &project,
            &json!({"permissions": {"enableAllProjectMcpServers": true}}),
        );
        let local = local_settings_path(cwd);
        let existing = json!({
            "theme": "dark",
            "permissions": {"mode": "default", "disabledMcpjsonServers": ["previously-rejected"]}
        });
        let before = existing_mode.map(|_mode| {
            let text = write_settings(&local, &existing);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&local, fs::Permissions::from_mode(_mode)).unwrap();
            }
            text
        });
        let servers = [project_server("x"), project_server("previously-rejected")];
        let mut governance = McpGovernance::load_with_paths(cwd, &paths).unwrap();
        assert_eq!(
            ProjectApprovalStatus::from_governance(&servers[0], Some(&governance)),
            Pending
        );

        let mut prompt = FakeApprovalPrompt {
            has_ui: true,
            choice,
            asked: Vec::new(),
        };
        run_project_approvals(
            &mut prompt,
            cwd,
            &paths,
            &mut governance,
            &servers[..1],
            |line| {
                panic!("unexpected log: {line}");
            },
        )
        .await
        .unwrap();
        assert_eq!(prompt.asked, ["x"]);
        assert_eq!(fs::read(&project).unwrap(), project_bytes.as_bytes());
        assert_eq!(
            ProjectApprovalStatus::from_governance(&servers[0], Some(&governance)),
            expected_status
        );
        if choice == Dismiss {
            if let Some(before) = before {
                assert_eq!(fs::read(&local).unwrap(), before.as_bytes());
            } else {
                assert!(!local.exists());
            }
            continue;
        }

        let content: Value = serde_json::from_slice(&fs::read(&local).unwrap()).unwrap();
        let mut expected = if before.is_some() {
            existing
        } else {
            json!({"permissions": {}})
        };
        let permissions = &mut expected["permissions"];
        match choice {
            Approve => permissions["enabledMcpjsonServers"] = json!(["x"]),
            ApproveAll => {
                permissions["enableAllProjectMcpServers"] = json!(true);
                assert_eq!(
                    ProjectApprovalStatus::from_governance(&servers[1], Some(&governance)),
                    Rejected
                );
            }
            Reject => permissions["disabledMcpjsonServers"] = json!(["previously-rejected", "x"]),
            Dismiss => unreachable!(),
        }
        assert_eq!(content, expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&local).unwrap().permissions().mode() & 0o777,
                existing_mode.unwrap_or(0o600)
            );
        }
    }
}

#[tokio::test]
async fn project_approval_is_fail_closed_without_ui() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path();
    let paths = settings_paths(cwd);
    let local = local_settings_path(cwd);
    let before = write_settings(&local, &json!({"theme": "dark"}));
    let servers = [project_server("x")];
    let mut governance = McpGovernance::load_with_paths(cwd, &paths).unwrap();
    let mut prompt = FakeApprovalPrompt {
        has_ui: false,
        choice: ProjectApprovalChoice::Approve,
        asked: Vec::new(),
    };
    let mut logs = Vec::new();
    tokio::time::timeout(
        Duration::from_millis(500),
        run_project_approvals(
            &mut prompt,
            cwd,
            &paths,
            &mut governance,
            &servers,
            |line| {
                logs.push(line.to_owned());
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert!(prompt.asked.is_empty());
    assert_eq!(fs::read(&local).unwrap(), before.as_bytes());
    assert_eq!(
        logs,
        [r#"mcp: server "x" pending approval (non-interactive)"#]
    );
    assert_eq!(
        ProjectApprovalStatus::from_governance(&servers[0], Some(&governance)).describe_state(),
        Some("pending approval")
    );
}

#[tokio::test]
async fn project_approve_all_skips_other_prompts_and_cannot_override_policy() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path();
    let paths = settings_paths(cwd);
    write_settings(
        &paths.managed_settings,
        &json!({"deniedMcpServers": ["blocked"]}),
    );
    let servers = [
        project_server("blocked"),
        project_server("x"),
        project_server("y"),
    ];
    let mut governance = McpGovernance::load_with_paths(cwd, &paths).unwrap();
    let mut prompt = FakeApprovalPrompt {
        has_ui: true,
        choice: ProjectApprovalChoice::ApproveAll,
        asked: Vec::new(),
    };
    run_project_approvals(&mut prompt, cwd, &paths, &mut governance, &servers, |_| {})
        .await
        .unwrap();
    assert_eq!(prompt.asked, ["x"]);
    assert_eq!(
        governance.approval_state("blocked"),
        kiana_config::McpApprovalState::Approved
    );
    assert_eq!(
        ProjectApprovalStatus::from_governance(&servers[0], Some(&governance)),
        ProjectApprovalStatus::PolicyDenied
    );
    assert_eq!(
        ProjectApprovalStatus::from_governance(&servers[2], Some(&governance)),
        ProjectApprovalStatus::Approved
    );
}
