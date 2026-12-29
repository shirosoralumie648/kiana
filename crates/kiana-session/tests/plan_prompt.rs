//! WP09-AC30 planning prompt policy at the model request boundary.

use crate::common;

use std::sync::{Arc, Mutex};

use common::{
    Harness, HarnessOptions, create_harness, run, settings_from_json, simple_tool_definition,
};
use indexmap::IndexMap;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{AssistantContentBlock, Message, StopReason, SystemMessage, UserContent};
use kiana_ai::utils::{text::get_system_message_text, transcript::get_current_system_message};
use kiana_ext_api::system_prompt::BuildSystemPromptOptions;
use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::build_system_prompt_sections;
use kiana_session::agent_session::{
    AgentSessionEvent, PlanStep, PlanStepStatus, PromptOptions, SessionPlanState,
};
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

#[tokio::test]
async fn model_receives_described_plan_tool_schema() {
    run(async {
        for (tracking, name, list, label) in [
            ("update_plan", "update_plan", "plan", "step"),
            ("todo_write", "TodoWrite", "todos", "content"),
        ] {
            let harness = create_harness(HarnessOptions {
                settings: Some(settings_from_json(
                    json!({"planning": {"tracking": tracking}}),
                )),
                ..Default::default()
            })
            .await;
            let system = next_system_message(&harness).await;
            let tools = system.tools_added.expect("model receives tools");
            let tool = tools
                .iter()
                .find(|tool| tool.name == name)
                .expect("plan tool declared");
            let list_schema = &tool.parameters["properties"][list];
            assert_eq!(list_schema["type"], "array");
            let fields = &list_schema["items"]["properties"];
            assert_eq!(fields[label]["type"], "string");
            for field in [label, "status", "activeForm"] {
                assert!(
                    fields[field]["description"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty())
                );
            }
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn model_keeps_same_name_custom_plan_tool_schema() {
    run(async {
        let builtin = create_harness(HarnessOptions::default()).await;
        let schema = builtin
            .session
            .get_tool_definition("update_plan")
            .expect("built-in plan tool")
            .parameters;
        builtin.cleanup();
        let mut custom = simple_tool_definition("update_plan", "custom plan tool", None);
        custom.parameters = schema.clone();
        custom.default_active = Some(true);
        let harness = create_harness(HarnessOptions {
            custom_tools: vec![custom],
            ..Default::default()
        })
        .await;
        assert!(!harness.session.is_builtin_plan_tool("update_plan"));
        let system = next_system_message(&harness).await;
        let tools = system.tools_added.expect("model receives tools");
        let tool = tools
            .iter()
            .find(|tool| tool.name == "update_plan")
            .expect("custom tool declared");
        assert_eq!(tool.parameters, schema);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn permission_and_plan_changes_keep_the_cached_system_prompt_prefix() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let first = next_system_message(&harness).await;

        harness.session.set_permission_mode(PermissionMode::ReadOnly);
        let after_permission_change = next_system_message(&harness).await;
        assert_eq!(
            first.sections, after_permission_change.sections,
            "changing permission mode must append context instead of rewriting the cached system prompt"
        );

        harness.session.set_permission_mode(PermissionMode::Default);
        harness.session.enter_plan_mode().expect("enter plan mode");
        let after_plan_change = next_system_message(&harness).await;
        assert_eq!(
            first.sections, after_plan_change.sections,
            "entering plan mode must preserve the cached system prompt prefix"
        );
        assert!(harness
            .session
            .messages()
            .iter()
            .any(|message| common::get_message_text(message)
                .contains("Session context changed")));
        harness.cleanup();
    })
    .await;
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
async fn planning_prompt_is_byte_stable_and_reports_removed_tools() {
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
        assert!(planning_text(&message).is_some());
        assert!(get_system_message_text(&message).contains("<planning>"));
        assert!(
            harness.session.messages().iter().any(
                |message| common::get_message_text(message).contains("Session context changed")
            )
        );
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

fn completed_plan() -> SessionPlanState {
    SessionPlanState {
        plan_mode: true,
        steps: plan(true)
            .steps
            .into_iter()
            .map(|mut step| {
                step.status = PlanStepStatus::Completed;
                step
            })
            .collect(),
        ..Default::default()
    }
}

fn reminder_texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::User(user) => match &user.content {
                UserContent::Text(text) if text.starts_with("<plan-reminder ") => {
                    Some(text.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn captured_step(
    captured: &Arc<Mutex<Vec<Vec<Message>>>>,
    tool_call: bool,
    call_index: usize,
) -> FauxResponseStep {
    let captured = Arc::clone(captured);
    FauxResponseStep::message_factory(move |input| {
        let messages = input.context.as_context().messages.clone();
        captured.lock().unwrap().push(messages);
        async move {
            if tool_call {
                faux_assistant_message(
                    AssistantContentBlock::ToolCall(faux_tool_call(
                        "ping",
                        [("n".to_string(), json!(call_index))].into(),
                    )),
                    FauxAssistantMessageOptions {
                        stop_reason: Some(StopReason::ToolUse),
                        ..Default::default()
                    },
                )
            } else {
                faux_assistant_message("done", Default::default())
            }
        }
    })
}

async fn ping_harness() -> Harness {
    let mut ping = simple_tool_definition("ping", "Ping", None);
    ping.default_active = Some(true);
    create_harness(HarnessOptions {
        custom_tools: vec![ping],
        ..Default::default()
    })
    .await
}

#[tokio::test]
async fn stale_plan_reminds_once_then_wraps_up_once() {
    run(async {
        let harness = ping_harness().await;
        harness.session.set_plan_state(plan(true));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let mut responses = Vec::new();
        for index in 0..14 {
            responses.push(captured_step(&captured, true, index));
        }
        for _ in 0..2 {
            responses.push(captured_step(&captured, false, 0));
        }
        harness.set_responses(responses);
        harness
            .session
            .prompt("Continue the plan".into(), PromptOptions::default())
            .await
            .unwrap();

        let requests = captured.lock().unwrap().clone();
        assert_eq!(
            requests.len(),
            16,
            "stale + wrap-up reminders must not loop"
        );
        for (index, request) in requests.iter().enumerate() {
            let reminders = reminder_texts(request);
            if index < 8 {
                assert!(reminders.is_empty(), "unexpected early reminder at {index}");
                continue;
            }
            let expected = if index == 15 { 2 } else { 1 };
            assert_eq!(reminders.len(), expected, "unexpected reminders at {index}");
            assert!(reminders[0].starts_with("<plan-reminder kind=\"stale\""));
            assert!(reminders[0].contains("Replace test fixtures"));
            assert!(reminders[0].contains("Verify test fixtures"));
            if index == 15 {
                assert!(reminders[1].starts_with("<plan-reminder kind=\"wrap-up\""));
                assert!(reminders[1].contains("Replace test fixtures"));
                assert!(reminders[1].contains("Verify test fixtures"));
            }
        }

        let stale_request = &requests[8];
        assert!(stale_request.starts_with(&requests[7]));
        assert_eq!(stale_request.len(), requests[7].len() + 3);
        assert!(stale_request.last().is_some_and(|message| {
            matches!(message, Message::User(user)
                if matches!(&user.content, UserContent::Text(text)
                    if text.starts_with("<plan-reminder kind=\"stale\"")))
        }));

        let wrap_up_request = &requests[15];
        assert!(wrap_up_request.starts_with(&requests[14]));
        assert_eq!(wrap_up_request.len(), requests[14].len() + 2);
        let tail = &wrap_up_request[requests[14].len()..];
        assert!(matches!(
            &tail[0],
            Message::Assistant(assistant)
                if assistant.content.iter().any(|block| matches!(
                    block,
                    AssistantContentBlock::Text(text) if text.text == "done"
                ))
        ));
        assert!(matches!(
            &tail[1],
            Message::User(user)
                if matches!(&user.content, UserContent::Text(text)
                    if text.starts_with("<plan-reminder kind=\"wrap-up\""))
        ));

        let notices = harness.events_of_type("hook_notification");
        assert_eq!(notices.len(), 1);
        assert!(matches!(
            &notices[0],
            AgentSessionEvent::HookNotification { message, level, hook_event }
                if message == "计划还有 2 步没完成"
                    && level == "info"
                    && hook_event == "plan_reminder"
        ));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn initial_plan_wraps_up_after_two_tool_results() {
    run(async {
        let harness = ping_harness().await;
        harness.session.set_plan_state(plan(true));
        let captured = Arc::new(Mutex::new(Vec::new()));
        harness.set_responses(vec![
            captured_step(&captured, true, 0),
            captured_step(&captured, true, 1),
            captured_step(&captured, false, 0),
            captured_step(&captured, false, 0),
        ]);
        harness
            .session
            .prompt("Continue the plan".into(), PromptOptions::default())
            .await
            .unwrap();
        let requests = captured.lock().unwrap().clone();
        assert_eq!(requests.len(), 4);
        assert!(
            requests[..3]
                .iter()
                .all(|request| reminder_texts(request).is_empty())
        );
        let reminders = reminder_texts(&requests[3]);
        assert_eq!(reminders.len(), 1);
        assert!(reminders[0].starts_with("<plan-reminder kind=\"wrap-up\""));
        assert!(reminders[0].contains("Replace test fixtures"));
        assert!(reminders[0].contains("Verify test fixtures"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn topic_change_resets_stale_plan_state() {
    run(async {
        let harness = ping_harness().await;
        harness.session.set_plan_state(plan(true));
        let captured = Arc::new(Mutex::new(Vec::new()));
        harness.set_responses(vec![
            captured_step(&captured, true, 0),
            captured_step(&captured, false, 0),
            captured_step(&captured, false, 0),
        ]);
        harness
            .session
            .prompt("Start the plan".into(), PromptOptions::default())
            .await
            .unwrap();
        harness
            .session
            .prompt("Different topic".into(), PromptOptions::default())
            .await
            .unwrap();

        let requests = captured.lock().unwrap().clone();
        assert_eq!(
            requests.len(),
            3,
            "new topic must not trigger old plan wrap-up"
        );
        for request in &requests {
            assert!(reminder_texts(request).is_empty());
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn no_plan_or_finished_plan_adds_no_plan_reminder() {
    run(async {
        for finished in [false, true] {
            let harness = ping_harness().await;
            if finished {
                harness.session.set_plan_state(completed_plan());
            }
            let captured = Arc::new(Mutex::new(Vec::new()));
            let mut responses = Vec::new();
            for index in 0..10 {
                responses.push(captured_step(&captured, true, index));
            }
            responses.push(captured_step(&captured, false, 0));
            harness.set_responses(responses);
            harness
                .session
                .prompt("Keep working".into(), PromptOptions::default())
                .await
                .unwrap();

            let requests = captured.lock().unwrap().clone();
            assert_eq!(requests.len(), 11);
            for request in &requests {
                assert!(reminder_texts(request).is_empty());
            }
            assert!(harness.events_of_type("hook_notification").is_empty());
            harness.cleanup();
        }
    })
    .await;
}
