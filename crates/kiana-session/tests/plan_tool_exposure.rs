//! WP09-AC29 tool exposure at the model and subagent boundaries.

use crate::common;

use common::{
    HarnessOptions, create_harness, faux_text_response, faux_tool_response, run, settings_from_json,
};
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::StopReason;
use kiana_config::settings::tools::DEFAULT_TOOL_NAMES;
use kiana_policy::PermissionMode;
use kiana_session::agent_session::{PlanStep, PlanStepStatus, PromptOptions};
use kiana_session::panel_commands::{PlanCommand, parse_plan_command};
use serde_json::json;

const CONTROL: &[&str] = &["AskUserQuestion", "EnterPlanMode", "ExitPlanMode"];
const ALWAYS: &[&str] = &["wait", "send_message_to_user"];
const TASK_FAMILY: &[&str] = &[
    "task",
    "task_interrupt",
    "task_resume",
    "task_send",
    "task_wait",
];
const TASK_UNAVAILABLE: &str = "planning.task_tools_unavailable";

fn assert_names(mut actual: Vec<String>, extra: &[&str]) {
    let mut expected = DEFAULT_TOOL_NAMES.to_vec();
    expected.push("notebook_edit");
    expected.extend_from_slice(extra);
    expected.sort_unstable();
    expected.dedup();
    actual.sort_unstable();
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn plan_tool_exposure_matrix() {
    run(async {
        for (tracking, mode, excluded, extra) in [
            ("update_plan", "approval", None, &["update_plan"][..]), // a
            ("todo_write", "approval", None, &["TodoWrite"][..]),    // b
            ("off", "approval", None, &[][..]),                      // c
            ("task_tools", "approval", None, &["task"][..]),         // d
            ("task_tools", "approval", Some("task"), &[][..]),       // d, unavailable
            ("update_plan", "off", None, &["update_plan"][..]),      // e
            ("update_plan", "approval", Some("update_plan"), &[][..]), // g
        ] {
            let harness = create_harness(HarnessOptions {
                settings: Some(settings_from_json(json!({"planning": {
                    "tracking": tracking, "planMode": mode, "plansDirectory": "plans",
                    "context": {"inject": "always"}
                }}))),
                excluded_tool_names: excluded.map(|name| vec![name.to_string()]),
                ..Default::default()
            })
            .await;
            let session = &harness.session;
            let control = if mode == "off" {
                &CONTROL[..1]
            } else {
                CONTROL
            };
            let task_family: &[&str] = if excluded == Some("task") {
                &[]
            } else {
                TASK_FAMILY
            };
            let expected = [control, task_family, extra, ALWAYS].concat();
            for _ in 0..3 {
                assert_names(session.get_active_tool_names(), &expected);
                let registered: Vec<_> = session
                    .get_all_tools()
                    .into_iter()
                    .map(|tool| tool.name)
                    .collect();
                let unique: std::collections::HashSet<_> = registered.iter().collect();
                assert_eq!(registered.len(), unique.len(), "{tracking}: {registered:?}");
                if let Some(excluded) = excluded {
                    assert!(!registered.iter().any(|name| name == excluded));
                }
                assert_eq!(
                    session
                        .settings_config_diagnostics()
                        .iter()
                        .filter(|message| message.as_str() == TASK_UNAVAILABLE)
                        .count(),
                    usize::from(excluded == Some("task")),
                );
                session.set_permission_mode(PermissionMode::Default);
            }

            if mode != "off" {
                // EnterPlanMode rebuilds the table during an active run and defers publication.
                harness.set_responses(vec![
                    faux_tool_response(
                        faux_tool_call("EnterPlanMode", Default::default()),
                        StopReason::ToolUse,
                    ),
                    faux_text_response("Ready"),
                ]);
                session
                    .prompt("Start planning".into(), PromptOptions::default())
                    .await
                    .unwrap();
                assert!(session.plan_state().plan_mode);
                assert_names(session.get_active_tool_names(), &expected);
            }

            // f: the production subagent tool pool inherits tracking and omits parent controls.
            let child_tracking: Vec<_> = extra
                .iter()
                .copied()
                .filter(|name| *name != "task")
                .collect();
            assert_names(
                session.subagent_parent_context().tools.names(),
                &[&CONTROL[..1], child_tracking.as_slice(), ALWAYS].concat(),
            );

            if tracking == "off" || excluded == Some("update_plan") {
                let mut plan = session.plan_state();
                plan.steps.push(PlanStep {
                    step: "Exposure test step".into(),
                    status: PlanStepStatus::Pending,
                    active_form: None,
                });
                session.set_plan_state(plan);
            }
            if tracking == "off" {
                harness.set_responses(vec![faux_text_response("Done")]);
                session
                    .prompt("Continue".into(), PromptOptions::default())
                    .await
                    .unwrap();
                let prompt = session.system_prompt();
                for absent in [
                    "<planning>",
                    "Exposure test step",
                    "update_plan",
                    "TodoWrite",
                ] {
                    assert!(!prompt.contains(absent), "{absent}: {prompt}");
                }
            }
            if excluded == Some("update_plan") {
                assert!(matches!(
                    parse_plan_command("/plan approve"),
                    Some(Ok(PlanCommand::Approve)),
                ));
                // This is the TUI dispatch target for /plan approve.
                session
                    .settings_manager()
                    .set_cli_overrides(json!({"planning":{"planMode":"advisory"}}));
                assert_eq!(
                    session.exit_plan_mode(None).await.unwrap(),
                    "Exited plan mode"
                );
                assert!(session.plan_state().approved);
            }
            harness.cleanup();
        }
    })
    .await;
}

#[test]
fn canonical_names_preserve_the_builtin_tool_name_contract() {
    use kiana_tools::index::ToolName;

    assert_eq!(
        ToolName::ALL.map(ToolName::as_str),
        [
            "read",
            "bash",
            "powershell",
            "edit",
            "write",
            "grep",
            "find",
            "ls",
            "notebook_edit",
            "lsp",
        ],
    );
    assert_eq!(
        "update_plan".parse::<ToolName>().unwrap_err().to_string(),
        "Unknown tool name: update_plan",
    );
}
