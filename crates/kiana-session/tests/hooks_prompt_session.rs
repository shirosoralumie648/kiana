use crate::common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response,
    get_assistant_texts, get_tool_result, run, settings_from_json,
};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxModelDefinition, FauxResponseStep, faux_assistant_message,
    faux_tool_call,
};
use kiana_ai::types::{Message, StopReason};
use kiana_ai::utils::text::{content_text_user, content_text_user_content};
use kiana_policy::hooks::{HookAuditOutcome, HookEvent};
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

async fn harness_with_hooks(hooks: Value, models: &[&str]) -> Harness {
    create_harness(HarnessOptions {
        settings: Some(settings_from_json(json!({
            "hooks": hooks,
            "permissions": {"mode": "bypass"},
        }))),
        models: Some(
            models
                .iter()
                .map(|id| FauxModelDefinition {
                    id: (*id).to_owned(),
                    ..Default::default()
                })
                .collect(),
        ),
        ..Default::default()
    })
    .await
}

fn bash_step(command: &str) -> FauxResponseStep {
    faux_tool_response(
        faux_tool_call(
            "bash",
            [("command".to_owned(), json!(command))]
                .into_iter()
                .collect(),
        ),
        StopReason::ToolUse,
    )
}

#[tokio::test]
async fn prompt_hook_denies_with_reason_from_faux_model() {
    run(async {
        let harness = harness_with_hooks(json!({
            "PreToolUse": [{"matcher": "bash", "hooks": [{
                "type": "prompt", "prompt": "Check: $ARGUMENTS", "statusMessage": "Checking tool"
            }]}]
        }), &["current-model"]).await;
        harness.set_responses(vec![
            bash_step("touch should-not-exist"),
            FauxResponseStep::message_factory(|request| async move {
                let [Message::System(_), Message::User(user)] =
                    request.context.0.messages.as_slice()
                else {
                    panic!(
                        "expected an isolated model request: {:?}",
                        request.context.0.messages
                    );
                };
                let text = content_text_user_content(&user.content, "");
                let input =
                    kiana_json::parse(text.strip_prefix("Check: ").expect("rendered prompt"))
                        .unwrap();
                assert_eq!(input["tool_name"], "bash");
                assert_eq!(input["tool_input"]["command"], "touch should-not-exist");
                faux_assistant_message(
                    r#"{"ok":false,"reason":"requires a review"}"#,
                    Default::default(),
                )
            }),
            faux_text_response("done"),
        ]);

        harness
            .session
            .prompt("please run it".to_owned(), PromptOptions::default())
            .await
            .unwrap();
        let result = get_tool_result(&harness, "bash");
        assert!(result.is_error);
        assert!(content_text_user(&result.content, "").contains("requires a review"));
        assert!(!harness.temp_dir.path().join("should-not-exist").exists());
        assert_eq!(get_assistant_texts(&harness), ["", "done"]);
        assert!(
            harness
                .session
                .messages()
                .iter()
                .all(|message| !common::get_message_text(message).contains("Check: "))
        );
        let records = harness.session.hook_audit_records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].handler.to_string(), "prompt:current-model");
        assert_eq!(records[0].outcome, HookAuditOutcome::Blocked);
        let lifecycle: Vec<_> = harness
            .events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                AgentSessionEvent::HookStarted {
                    hook_event,
                    status_message,
                } if hook_event == "PreToolUse" => status_message.clone().map(Some),
                AgentSessionEvent::HookFinished { hook_event } if hook_event == "PreToolUse" => {
                    Some(None)
                }
                _ => None,
            })
            .collect();
        assert_eq!(lifecycle, [Some("Checking tool".to_owned()), None]);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn prompt_hook_selected_model_is_recorded() {
    run(async {
        let harness = harness_with_hooks(
            json!({
                "PreToolUse": [{"matcher": "bash", "hooks": [
                    {"type": "prompt", "prompt": "Use current"},
                    {"type": "prompt", "prompt": "Use override", "model": "hook-model"}
                ]}]
            }),
            &["initial-model", "new-current-model", "hook-model"],
        )
        .await;
        harness
            .session
            .set_model(
                harness.get_model(Some("new-current-model")).unwrap(),
                Default::default(),
            )
            .await
            .unwrap();
        let mut responses = vec![bash_step("echo checked")];
        responses.extend(["new-current-model", "hook-model"].map(|expected| {
            FauxResponseStep::message_factory(move |request| async move {
                assert_eq!(request.model.id, expected);
                faux_assistant_message(r#"{"ok":true}"#, Default::default())
            })
        }));
        responses.push(faux_text_response("done"));
        harness.set_responses(responses);

        harness
            .session
            .prompt("run it".to_owned(), PromptOptions::default())
            .await
            .unwrap();
        let records = harness.session.hook_audit_records();
        let handlers: Vec<_> = records
            .iter()
            .map(|record| {
                assert_eq!(record.outcome, HookAuditOutcome::Success);
                record.handler.to_string()
            })
            .collect();
        assert_eq!(handlers, ["prompt:new-current-model", "prompt:hook-model"]);
        assert!(!get_tool_result(&harness, "bash").is_error);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn prompt_hook_failure_does_not_change_tool_flow() {
    run(async {
        let cancelled_signal = Arc::new(Mutex::new(None::<CancellationToken>));
        let timeout_step = FauxResponseStep::message_factory({
            let captured = cancelled_signal.clone();
            move |request| {
                let captured = captured.clone();
                async move {
                    let signal = request
                        .options
                        .unwrap()
                        .signal
                        .expect("hook cancellation token");
                    *captured.lock().unwrap() = Some(signal.clone());
                    signal.cancelled().await;
                    faux_assistant_message(r#"{"ok":true}"#, Default::default())
                }
            }
        });
        let error_step = FauxResponseStep::Message(faux_assistant_message(
            "",
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::Error),
                error_message: Some("provider failure".to_owned()),
                ..Default::default()
            },
        ));
        for (step, expected_warning) in [
            (faux_text_response("invalid response"), "invalid JSON"),
            (
                faux_text_response(r#"{"reason":"missing"}"#),
                "boolean `ok`",
            ),
            (timeout_step, "timed out"),
            (error_step, "provider failure"),
        ] {
            let hook = json!({"type": "prompt", "prompt": "Check", "timeout": 1});
            let harness = harness_with_hooks(
                json!({
                    "PreToolUse": [{"matcher": "bash", "hooks": [hook.clone()]}],
                    "Stop": [{"hooks": [hook]}]
                }),
                &["current-model"],
            )
            .await;
            harness.set_responses(vec![
                bash_step("echo tool-ran"),
                step.clone(),
                faux_text_response("done"),
                step,
            ]);

            tokio::time::timeout(
                Duration::from_secs(10),
                harness
                    .session
                    .prompt("run it".to_owned(), PromptOptions::default()),
            )
            .await
            .expect("hook timeout did not release the turn")
            .unwrap();
            let result = get_tool_result(&harness, "bash");
            assert!(!result.is_error, "{result:?}");
            assert!(content_text_user(&result.content, "").contains("tool-ran"));
            assert_eq!(get_assistant_texts(&harness), ["", "done"]);
            let records = harness.session.hook_audit_records();
            assert_eq!(
                records
                    .iter()
                    .map(|record| record.event)
                    .collect::<Vec<_>>(),
                [HookEvent::PreToolUse, HookEvent::Stop]
            );
            for record in records {
                assert_eq!(record.outcome, HookAuditOutcome::Warning);
                assert!(
                    record
                        .warnings
                        .iter()
                        .any(|warning| warning.contains(expected_warning)),
                    "{record:?}"
                );
            }
            assert_eq!(harness.get_pending_response_count(), 0);
            harness.cleanup();
        }
        assert!(
            cancelled_signal
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        );
    })
    .await;
}
