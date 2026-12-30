//! Request-boundary coverage for unattended Agent planning.
use crate::session_support::{RuntimeHostOptions, run, runtime_host};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{AssistantContentBlock, Message, StopReason, UserContent};
use kiana_ai::utils::{text::get_system_message_text, transcript::get_current_system_message};
use kiana_config::settings::PlanMode;
use kiana_session::agent_session::PromptOptions;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn unattended_plan_requests_do_not_ask_or_assume_approval() {
    run(async {
        for (unattended, mode, enter, exclude_ask) in [
            (true, "approval", true, false),
            (true, "advisory", true, false),
            (true, "approval", false, false),
            (false, "approval", true, false),
            (false, "approval", true, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join(".kiana")).unwrap();
            std::fs::write(dir.path().join(".kiana/settings.json"), format!(r#"{{"planning":{{"tracking":"update_plan","planMode":"{mode}"}}}}"#)).unwrap();
            let host = runtime_host(RuntimeHostOptions { cwd: Some(dir.path().to_string_lossy().into_owned()), ..Default::default() }).await;
            host.bind_extensions().await;
            let session = host.runtime.session();
            // The runtime starts untrusted, so the temporary project's advisory
            // setting would otherwise be ignored in favor of default approval.
            let settings = session.settings_manager();
            settings.set_project_trusted(true);
            let expected = match mode {
                "approval" => PlanMode::Approval,
                "advisory" => PlanMode::Advisory,
                _ => unreachable!(),
            };
            assert_eq!(settings.get_planning_settings().plan_mode, expected);
            if exclude_ask {
                let names = session.get_active_tool_names().into_iter().filter(|name| name != "AskUserQuestion").collect();
                session.set_active_tools_by_name(names);
            }
            session.set_unattended(unattended);
            let captured = Arc::new(Mutex::new(Vec::<Vec<Message>>::new()));
            let capture = |call_enter: bool| {
                let captured = Arc::clone(&captured);
                FauxResponseStep::message_factory(move |input| {
                    captured
                        .lock()
                        .unwrap()
                        .push(input.context.as_context().messages.clone());
                    async move {
                        if call_enter {
                            faux_assistant_message(
                                AssistantContentBlock::ToolCall(faux_tool_call(
                                    "EnterPlanMode",
                                    Default::default(),
                                )),
                                FauxAssistantMessageOptions {
                                    stop_reason: Some(StopReason::ToolUse),
                                    ..Default::default()
                                },
                            )
                        } else {
                            faux_assistant_message("Done", Default::default())
                        }
                    }
                })
            };
            let mut responses = vec![capture(enter)];
            if enter {
                responses.push(capture(false));
            }
            host.set_responses(responses);
            session
                .prompt("Investigate and plan".into(), PromptOptions::default())
                .await
                .unwrap();
            if enter {
                assert!(session.messages().iter().any(|message| matches!(message, AgentMessage::Standard(Message::ToolResult(result)) if result.tool_name == "EnterPlanMode" && !result.is_error)));
                assert!(session.plan_state().plan_mode);
                assert!(!session.plan_state().approved);
            }
            let requests = captured.lock().unwrap().clone();
            let first_system = get_current_system_message(&requests[0]).unwrap();
            let request = requests.last().unwrap();
            let system = get_current_system_message(request).unwrap();
            assert_eq!(
                first_system.sections, system.sections,
                "plan transition must preserve system prefix"
            );
            let system_text = get_system_message_text(&system);
            assert_eq!(
                system_text.contains("Do not ask the user questions or wait for an answer"),
                unattended
            );
            let reminder = request
                .iter()
                .filter_map(|message| match message {
                    Message::User(user) => match &user.content {
                        UserContent::Text(text) if text.starts_with("<plan-state ") => {
                            Some(text.as_str())
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .last()
                .unwrap_or_default();
            assert_eq!(reminder.contains("You are in plan mode."), enter);
            assert_eq!(
                reminder.contains("For noncritical missing information"),
                unattended && enter
            );
            assert_eq!(
                reminder.contains("ask all questions in one message"),
                !unattended && enter && exclude_ask
            );
            assert_eq!(
                reminder.contains("use `AskUserQuestion` to ask all questions"),
                !unattended && enter && !exclude_ask
            );
            assert_eq!(
                reminder.contains("report the plan as pending approval"),
                unattended && enter && mode == "approval"
            );
            assert_eq!(
                reminder.contains("Start implementation after leaving plan mode"),
                unattended && enter && mode == "advisory"
            );
            if unattended {
                assert!(!reminder.contains("ask all questions"));
                assert!(!reminder.contains("Wait for approval before implementing"));
                if enter && mode == "approval" {
                    assert!(reminder.contains("Do not wait for a chat reply or implement without approval."));
                }
            }
            host.dispose().await;
        }
    })
    .await;
}
