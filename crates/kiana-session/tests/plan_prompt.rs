//! WP09-AC30 planning prompt policy at the model request boundary.

use crate::common;

use std::sync::{Arc, Mutex};

use common::{
    Harness, HarnessOptions, create_harness, run, settings_from_json, simple_tool_definition,
};
use indexmap::IndexMap;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_ai::types::{Message, SystemMessage, UserContent};
use kiana_ai::utils::{text::get_system_message_text, transcript::get_current_system_message};
use kiana_ext_api::system_prompt::BuildSystemPromptOptions;
use kiana_resources::system_prompt::build_system_prompt_sections;
use kiana_session::agent_session::{PlanStep, PlanStepStatus, PromptOptions, SessionPlanState};
use serde_json::json;

fn plan(active: bool) -> SessionPlanState {
    SessionPlanState {
        plan_mode: active,
        steps: [
            ("Gather test fixtures", PlanStepStatus::Completed),
            ("Replace test fixtures", PlanStepStatus::InProgress),
            ("Verify test fixtures", PlanStepStatus::Pending),
        ]
        .into_iter()
        .map(|(label, status)| PlanStep {
            step: label.into(),
            status,
            active_form: None,
        })
        .collect(),
        ..Default::default()
    }
}

async fn next_system_message(harness: &Harness) -> SystemMessage {
    next_plan_request(harness).await.0
}

async fn next_plan_request(harness: &Harness) -> (SystemMessage, String) {
    let captured = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&captured);
    harness.set_responses(vec![FauxResponseStep::message_factory(move |input| {
        let sink = Arc::clone(&sink);
        let context = input.context.as_context();
        let system = get_current_system_message(&context.messages);
        let reminder = context
            .messages
            .iter()
            .find_map(|message| {
                if let Message::User(user) = message
                    && let UserContent::Text(text) = &user.content
                    && text.starts_with("<plan-state ")
                {
                    return Some(text.clone());
                }
                None
            })
            .unwrap_or_default();
        async move {
            *sink.lock().unwrap() = system.map(|s| (s, reminder));
            faux_assistant_message("Done", Default::default())
        }
    })]);
    harness
        .session
        .prompt("Show the current plan".into(), PromptOptions::default())
        .await
        .unwrap();
    captured
        .lock()
        .unwrap()
        .take()
        .expect("expected a system message")
}

fn planning_text(message: &SystemMessage) -> Option<&str> {
    message.sections.as_ref()?.get("planning")?.as_deref()
}

#[tokio::test]
async fn system_guidance_is_static_and_reminders_follow_policy() {
    run(async {
        for (mode, active, inject, completed, max_steps, show_rules, show_steps) in [
            ("approval", true, "auto", false, 20, true, true),
            ("strict", true, "auto", true, 20, true, true),
            ("advisory", true, "off", true, 20, true, false),
            ("approval", false, "auto", true, 20, false, false),
            ("approval", false, "always", true, 2, false, true),
            ("off", true, "auto", true, 20, false, false),
            ("off", false, "always", false, 20, false, true),
        ] {
            let harness = create_harness(HarnessOptions {
                settings: Some(settings_from_json(json!({ "planning": {
                    "tracking": "update_plan", "planMode": mode,
                    "context": { "inject": inject, "includeCompleted": completed, "maxSteps": max_steps }
                }}))),
                ..Default::default()
            }).await;
            harness.session.set_plan_state(plan(active));
            let (message,reminder) = next_plan_request(&harness).await;
            let section = planning_text(&message).unwrap();
            assert!(!section.contains("plan mode.") && !section.contains("Current plan steps"));
            assert!(section.starts_with("<planning>\n"));
            assert!(section.ends_with("\n</planning>"));
            assert_eq!(reminder.contains("You are in plan mode."), show_rules);
            assert_eq!(reminder.contains("Call `ExitPlanMode`"), show_rules);
            for required in [
                "First inspect existing implementations and similar features",
                "Do not ask the user for anything you can find in the code",
                "what problem to solve",
                "how you will change it",
                "which files to change",
                "exact paths, not placeholders",
                "how to verify",
                "with concrete commands",
                "risks, and open uncertainties",
                "For a small task, a few lines are enough",
                "recommend one and explain why",
                "mention each alternative in one sentence",
                "use `AskUserQuestion` to ask all questions in one call",
                "state what each question affects",
                "Do not use `AskUserQuestion` to ask whether the plan is acceptable",
                "use `ExitPlanMode` instead",
                "include it in the plan instead of working around the restriction",
                "implement the plan as written",
                "explain why before changing course",
            ] {
                assert_eq!(
                    reminder.contains(required),
                    show_rules,
                    "{mode}: {required}"
                );
            }
            assert_eq!(reminder.contains("Current plan steps"), show_steps);
            assert_eq!(reminder.contains("[x] Gather test fixtures"), show_steps && completed);
            assert_eq!(reminder.contains("[~] Replace test fixtures"), show_steps);
            assert_eq!(reminder.contains("[ ] Verify test fixtures"), show_steps && max_steps > 2);
            assert_eq!(section.lines().filter(|line| line.starts_with("## ")).collect::<Vec<_>>(), ["## update_plan"]);
            assert!(section.contains("Use `update_plan`"));
            assert!(section.contains("Preserve completed steps"));
            assert!(get_system_message_text(&message).contains("update_plan"));
            harness.cleanup();
        }
    }).await;
}

#[tokio::test]
async fn plan_guidance_only_names_declared_control_tools() {
    run(async {
        for (excluded, ask_named, exit_named, question_line) in [
            (
                None,
                true,
                true,
                "use `AskUserQuestion` to ask all questions in one call",
            ),
            (
                Some("AskUserQuestion"),
                false,
                true,
                "ask all questions in one message",
            ),
            (
                Some("ExitPlanMode"),
                true,
                false,
                "use `AskUserQuestion` to ask all questions in one call",
            ),
        ] {
            let harness = create_harness(HarnessOptions {
                settings: Some(settings_from_json(json!({ "planning": {
                    "tracking": "update_plan", "planMode": "approval"
                }}))),
                excluded_tool_names: excluded.map(|name| vec![name.to_owned()]),
                ..Default::default()
            })
            .await;
            harness.session.set_plan_state(plan(true));
            let (_, reminder) = next_plan_request(&harness).await;
            assert!(reminder.contains("You are in plan mode."), "{excluded:?}");
            assert_eq!(
                reminder.contains("`AskUserQuestion`"),
                ask_named,
                "{excluded:?}"
            );
            assert_eq!(
                reminder.contains("`ExitPlanMode`"),
                exit_named,
                "{excluded:?}"
            );
            assert!(reminder.contains(question_line), "{excluded:?}");
            assert!(reminder.contains("state what each question affects"));
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn no_plan_residue_when_tracking_off() {
    run(async {
        for (tracking, excluded) in [
            ("off", None),
            ("task_tools", Some("task")),
            ("update_plan", Some("update_plan")),
        ] {
            let harness = create_harness(HarnessOptions {
                settings: Some(settings_from_json(json!({ "planning": {
                    "tracking": tracking, "context": {"inject": "always"}
                }}))),
                excluded_tool_names: excluded.map(|name| vec![name.to_owned()]),
                ..Default::default()
            })
            .await;
            harness.session.set_plan_state(plan(true));
            let message = next_system_message(&harness).await;
            assert!(planning_text(&message).is_none());
            let text = get_system_message_text(&message);
            for absent in [
                "<planning>",
                "Current plan steps",
                "test fixtures",
                "update_plan",
                "TodoWrite",
            ] {
                assert!(!text.contains(absent), "{tracking}: {absent}");
            }
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn planning_prompt_mentions_only_the_declared_tracking_tool() {
    run(async {
        let mut task = simple_tool_definition("task", "Delegate a task", None);
        task.default_active = Some(true);
        for (tracking, tool, custom_tools, max_in_progress) in [
            ("todo_write", "TodoWrite", vec![], 1),
            ("todo_write", "TodoWrite", vec![], 2),
            ("task_tools", "task", vec![task], 1),
        ] {
            let harness = create_harness(HarnessOptions {
                settings: Some(settings_from_json(json!({ "planning": {
                    "tracking": tracking, "maxInProgress": max_in_progress
                }}))),
                custom_tools,
                ..Default::default()
            })
            .await;
            harness.session.set_plan_state(plan(true));
            let message = next_system_message(&harness).await;
            let section = planning_text(&message).unwrap();
            assert!(section.contains(&format!("## {tool}")));
            assert!(!get_system_message_text(&message).contains("update_plan"));
            if tool == "TodoWrite" {
                assert!(section.contains("pending, in_progress, and completed"));
                assert!(
                    section.contains(
                        "ONLY mark a task as completed when you have FULLY accomplished it"
                    )
                );
                let limit = if max_in_progress == 1 {
                    "Exactly ONE task must be in_progress"
                } else {
                    "at most 2 tasks in_progress"
                };
                assert!(section.contains(limit));
            } else {
                assert!(!section.contains("TodoWrite"));
                assert!(section.contains("Use `task` to delegate"));
            }
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn planning_prompt_is_byte_stable_and_clears_removed_tools() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness.session.set_plan_state(plan(true));
        let tools = harness.session.get_active_tool_names();
        harness.session.set_active_tools_by_name(tools.clone());
        let first = harness.session.system_prompt();
        assert!(first.contains("<planning>"));
        harness.session.set_active_tools_by_name(tools.clone());
        assert_eq!(first.as_bytes(), harness.session.system_prompt().as_bytes());

        let first_request = next_system_message(&harness).await;
        let second_request = next_system_message(&harness).await;
        assert_eq!(
            get_system_message_text(&first_request),
            get_system_message_text(&second_request)
        );
        harness.session.set_active_tools_by_name(
            tools
                .into_iter()
                .filter(|name| name != "update_plan")
                .collect(),
        );
        let message = next_system_message(&harness).await;
        assert!(planning_text(&message).is_none());
        assert!(!get_system_message_text(&message).contains("<planning>"));
        harness.cleanup();
    })
    .await;
}

#[test]
fn planning_section_name_uses_the_existing_section_validation() {
    let options = |name: &str| BuildSystemPromptOptions {
        sections: Some(IndexMap::from([(name.to_owned(), "Plan".to_owned())])),
        ..Default::default()
    };
    assert_eq!(
        build_system_prompt_sections(&options("planning")).unwrap()["planning"],
        "<planning>\nPlan\n</planning>"
    );
    assert_eq!(
        build_system_prompt_sections(&options("Planning!"))
            .unwrap_err()
            .name,
        "Planning!"
    );
}
