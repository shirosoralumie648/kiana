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
use kiana_ai::types::{
    AssistantContentBlock, Message, StopReason, SystemMessage, UserContent, UserContentBlock,
};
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

async fn next_plan_request(harness: &Harness) -> (SystemMessage, String, Vec<String>) {
    let captured = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&captured);
    harness.set_responses(vec![FauxResponseStep::message_factory(move |input| {
        let sink = Arc::clone(&sink);
        let context = input.context.as_context();
        let system = get_current_system_message(&context.messages);
        // Prompt notes are request overlays, not user turns in session.messages().
        let notes = common::user_texts_in_context(context)
            .into_iter()
            .filter(|text| text.starts_with("Session context changed"))
            .collect();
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
            *sink.lock().unwrap() = system.map(|s| (s, reminder, notes));
            faux_assistant_message("Done", Default::default())
        }
    })]);
    harness
        .session
        .prompt("Continue the plan".into(), PromptOptions::default())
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
        let (after_permission_change, _, notes) = next_plan_request(&harness).await;
        assert!(
            notes.iter().any(|note| note.contains("Permission mode: read-only — ")),
            "{notes:?}"
        );
        assert_eq!(
            first.sections, after_permission_change.sections,
            "changing permission mode must append context instead of rewriting the cached system prompt"
        );

        harness.session.set_permission_mode(PermissionMode::Default);
        harness.session.enter_plan_mode().expect("enter plan mode");
        let (after_plan_change, reminder, _) = next_plan_request(&harness).await;
        assert_eq!(
            first.sections, after_plan_change.sections,
            "entering plan mode must preserve the cached system prompt prefix"
        );
        assert!(reminder.contains("You are in plan mode."), "{reminder}");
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
            let (message, reminder, _) = next_plan_request(&harness).await;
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
            let (_, reminder, _) = next_plan_request(&harness).await;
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
        let (message, _, notes) = next_plan_request(&harness).await;
        assert_eq!(first_request.sections, message.sections);
        assert_eq!(
            get_system_message_text(&first_request),
            get_system_message_text(&message)
        );
        assert!(planning_text(&message).is_some());
        assert!(get_system_message_text(&message).contains("<planning>"));
        assert!(
            notes.iter().any(|note| note.lines().any(|line| {
                line.strip_prefix("Tools removed: ")
                    .is_some_and(|tools| tools.split(", ").any(|name| name == "update_plan"))
            })),
            "{notes:?}"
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
async fn plan_relevance_controls_reminders_at_each_tool_count() {
    run(async {
        for (text, should_remind, completed) in [
            ("继续原计划", true, false),
            ("继续那个方案", true, false),
            ("Continue that plan", true, false),
            ("下一步怎样？", true, false),
            ("请先只处理第一个文件", true, false),
            ("请详细解释第二步", true, false),
            ("原计划补充条件：只读", true, false),
            ("补充条件：只读，不要修改文件", true, false),
            ("What is the next step?", true, false),
            ("原计划取消，不再替换或核对测试资料。现在只查会议室。", false, false),
            ("暂时搁置原计划", false, false),
            ("先放下之前的安排，晚点再做", false, false),
            ("Put the previous arrangement on hold, do it later", false, false),
            ("下一步改查会议室？", false, false),
            ("继续那个方案，不要继续那个方案", false, false),
            ("Continue that plan, do not continue that plan", false, false),
            ("继续那个方案，那个方案不要继续", false, false),
            ("Continue that plan, that plan should not continue", false, false),
            ("能不能把原计划第一步换成只读？", false, false),
            ("Could we make the first step read-only?", false, false),
            ("不同的话题", false, false),
            ("Continue the original plan", false, true),
        ] {
            for count in [0, 1, 2, 3, 8] {
                let harness = ping_harness().await;
                harness.session.set_plan_state(if completed { completed_plan() } else { plan(true) });
                let captured = Arc::new(Mutex::new(Vec::new()));
                harness.set_responses(vec![captured_step(&captured, true, 0), captured_step(&captured, false, 0)]);
                harness.session.prompt("Start the plan".into(), PromptOptions::default()).await.unwrap();
                let first_count = captured.lock().unwrap().len();
                let mut responses = (0..count).map(|i| captured_step(&captured, true, i)).collect::<Vec<_>>();
                responses.extend((0..2).map(|_| captured_step(&captured, false, 0)));
                harness.set_responses(responses);
                harness.session.prompt(text.into(), PromptOptions::default()).await.unwrap();
                let requests = captured.lock().unwrap().clone();
                let second = &requests[first_count..];
                assert_eq!(second.len(), count + 1 + usize::from(should_remind && count >= 2), "{text}, {count}");
                let reminders = reminder_texts(second.last().unwrap());
                assert_eq!(reminders.iter().any(|s| s.contains("kind=\"wrap-up\"")), should_remind && count >= 2, "{text}, {count}");
                assert_eq!(reminders.iter().any(|s| s.contains("kind=\"stale\"")), should_remind && count >= 8, "{text}, {count}");
                for reminder in reminders {
                    assert!(!reminder.contains("Gather test fixtures"));
                }
                let notices = harness.events_of_type("hook_notification");
                if !completed {
                    let notice = notices.last().expect("unfinished plan notice");
                    assert!(matches!(notice, AgentSessionEvent::HookNotification { message, .. }
                        if if should_remind { message.contains("没完成") } else { message.contains("继续原计划") }));
                } else {
                    assert!(notices.is_empty());
                }
                harness.cleanup();
            }
        }
    }).await;
}

#[tokio::test]
async fn paused_plan_mode_replaces_execution_instructions_with_reference_context() {
    run(async {
        let harness = ping_harness().await;
        harness.session.set_plan_state(plan(true));
        let captured = Arc::new(Mutex::new(Vec::new()));
        harness.set_responses(vec![captured_step(&captured, false, 0)]);
        harness
            .session
            .prompt("Start the plan".into(), PromptOptions::default())
            .await
            .unwrap();
        harness.set_responses(vec![captured_step(&captured, false, 0)]);
        harness
            .session
            .prompt("原计划取消，现在查询日程".into(), PromptOptions::default())
            .await
            .unwrap();
        let requests = captured.lock().unwrap().clone();
        let request = requests.last().unwrap();
        let previous = request.iter().position(|message| matches!(message,
            Message::User(user) if matches!(&user.content, UserContent::Text(text)
                if text.starts_with("<plan-state ") && text.contains("implement the plan as written"))
        )).expect("original plan guidance remains in the prefix");
        let changed = request.iter().position(|message| matches!(message,
            Message::User(user) if matches!(&user.content, UserContent::Blocks(blocks)
                if blocks.iter().any(|block| matches!(block, UserContentBlock::Text(text) if text.text.contains("原计划取消"))))
        )).expect("new user instruction");
        let (latest_index, latest) = request
            .iter()
            .enumerate()
            .filter_map(|(index, message)| match message {
                Message::User(user) => match &user.content {
                    UserContent::Text(text) if text.starts_with("<plan-state ") => Some((index, text)),
                    _ => None,
                },
                _ => None,
            })
            .last()
            .expect("replacement plan context");
        assert!(previous < changed && changed < latest_index);
        assert!(latest.contains("reference data"));
        assert!(!latest.contains("implement the plan as written"));
        assert!(latest.contains("Stored plan steps (reference only)"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn paused_plan_requires_explicit_resume_before_reminders() {
    run(async {
        let harness = ping_harness().await;
        harness.session.set_plan_state(plan(true));
        let captured = Arc::new(Mutex::new(Vec::new()));
        for text in [
            "Start the plan",
            "暂时搁置原计划",
            "原计划下一步是什么？",
            "继续原计划",
        ] {
            let start = captured.lock().unwrap().len();
            harness.set_responses(vec![
                captured_step(&captured, true, 0),
                captured_step(&captured, true, 1),
                captured_step(&captured, false, 0),
                captured_step(&captured, false, 0),
            ]);
            harness
                .session
                .prompt(text.into(), PromptOptions::default())
                .await
                .unwrap();
            let requests = captured.lock().unwrap().clone();
            let reminders = reminder_texts(requests.last().unwrap());
            let expected = text == "Start the plan" || text == "继续原计划";
            assert_eq!(
                requests.len() - start,
                if expected { 4 } else { 3 },
                "{text}"
            );
            if expected {
                assert!(reminders.last().unwrap().contains("Verify test fixtures"));
                assert!(!reminders.last().unwrap().contains("Gather test fixtures"));
            }
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn referenced_plan_resumes_only_after_an_explicit_directive() {
    run(async {
        for (pause, question, contradiction, object_first, resume) in [
            (
                "先放下之前的安排，晚点再做",
                "能不能把原计划第一步换成只读？",
                "继续那个方案，不要继续那个方案",
                "继续那个方案，那个方案不要继续",
                "继续那个方案",
            ),
            (
                "Put the previous arrangement on hold, do it later",
                "Could we make the first step read-only?",
                "Continue that plan, do not continue that plan",
                "Continue that plan, that plan should not continue",
                "Continue that plan",
            ),
        ] {
            let harness = ping_harness().await;
            harness.session.set_plan_state(plan(true));
            let captured = Arc::new(Mutex::new(Vec::new()));
            for (text, should_wrap) in [
                ("Start the plan", true),
                (pause, false),
                (question, false),
                (contradiction, false),
                (object_first, false),
                (resume, true),
            ] {
                let start = captured.lock().unwrap().len();
                harness.set_responses(vec![
                    captured_step(&captured, true, 0),
                    captured_step(&captured, true, 1),
                    captured_step(&captured, false, 0),
                    captured_step(&captured, false, 0),
                ]);
                harness
                    .session
                    .prompt(text.into(), PromptOptions::default())
                    .await
                    .unwrap();
                let requests = captured.lock().unwrap().clone();
                assert_eq!(
                    requests.len() - start,
                    if should_wrap { 4 } else { 3 },
                    "{text}"
                );
                assert_eq!(
                    harness.session.plan_state().steps,
                    plan(true).steps,
                    "recognition must not modify the plan"
                );
            }
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn scoped_checkpoint_does_not_restore_another_works_plan_or_resume_a_pause() {
    use kiana_session::subagent::WorkId;
    use kiana_session::work_context::{
        WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE, WorkContextCheckpoint, bind_work_checkpoint,
        checkpoint_v3_data,
    };
    use kiana_session_core::session_manager::SessionEntry;
    run(async {
        let harness = ping_harness().await;
        let captured = Arc::new(Mutex::new(Vec::new()));
        harness.session.set_active_work(Some(WorkId(1)));
        harness.session.with_session_manager_mut(|manager| {
            manager.append_custom_entry("kiana.plan.state", Some(json!({
                "schemaVersion": 1, "planId": "scoped-plan-a", "revision": 1,
                "steps": [{"step":"Work A task", "status":"pending"}],
                "planMode":"approval", "approved":false, "path":null, "content":null,
                "prePlanMode":null, "updatedAt":1, "explanation":null
            }))).unwrap();
        });
        harness.set_responses(vec![captured_step(&captured, false, 0)]);
        harness.session.prompt("暂时搁置原计划".into(), PromptOptions::default()).await.unwrap();
        harness.session.with_session_manager_mut(|manager| {
            let entries = manager.get_branch(None);
            let paused = entries.iter().rev().find_map(|entry| match entry {
                SessionEntry::Message(entry) if matches!(&entry.message,
                    kiana_agent_core::types::AgentMessage::Standard(Message::User(_))) => Some(entry.id.clone()),
                _ => None,
            }).expect("pause user entry");
            let checkpoint = WorkContextCheckpoint {
                work_uid: Some(format!("focus:{}:1", manager.get_session_id())),
                work_id: "1".into(), summary: "A checkpoint".into(), covered_entry_ids: vec![paused],
                created_at_ms: 1, policy_version: 2,
            };
            let bound = bind_work_checkpoint(&checkpoint, None, &entries).unwrap();
            manager.append_custom_entry(WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE, Some(checkpoint_v3_data(&bound))).unwrap();
        });
        let notices_before = harness.events_of_type("hook_notification").len();
        harness.session.set_active_work(Some(WorkId(2)));
        harness.set_responses(vec![captured_step(&captured, false, 0)]);
        harness.session.prompt("unrelated task".into(), PromptOptions::default()).await.unwrap();
        assert_eq!(harness.events_of_type("hook_notification").len(), notices_before);
        harness.session.set_active_work(Some(WorkId(1)));
        let start = captured.lock().unwrap().len();
        harness.set_responses(vec![captured_step(&captured, true, 0), captured_step(&captured, true, 1), captured_step(&captured, false, 0), captured_step(&captured, false, 0)]);
        harness.session.prompt("下一步怎样？".into(), PromptOptions::default()).await.unwrap();
        let requests = captured.lock().unwrap().clone();
        assert_eq!(requests.len() - start, 3);
        assert!(reminder_texts(requests.last().unwrap()).is_empty());
        let notices = harness.events_of_type("hook_notification");
        assert!(matches!(notices.last(), Some(AgentSessionEvent::HookNotification { message, .. }) if message.contains("计划提醒已搁置")));
        harness.cleanup();
    }).await;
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
