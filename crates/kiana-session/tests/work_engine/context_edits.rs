//! The same provider boundary as normal PM tool execution. No network.
use super::*;
use common::{Harness, HarnessOptions, create_harness, faux_text_response, settings_from_json};
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, FauxModelDefinition, faux_tool_call};
use kiana_ai::types::{
    AssistantContentBlock, Message, StopReason, TranscriptContext, UserContentBlock,
};
use kiana_session::context_edits::Peek;
use kiana_session::panel_commands::execute_headless;

const TOOL: &str = "propose_context_edit";
const OLD: &str = "EARLY_ASSISTANT_DISCUSSION";

async fn harness(state: &std::path::Path, mode: &str, manager: bool) -> Harness {
    let harness = create_harness(HarnessOptions {
        provider: Some("context-trials".into()),
        models: Some(vec![
            FauxModelDefinition::new("pm"),
            FauxModelDefinition::new("side"),
        ]),
        settings: Some(settings_from_json(json!({
            "work":{"context":{"compiler":"on","edits":mode,
                "manager":{"enabled":manager,"model":"context-trials/side","pmTier":"strong"}}},
            "compaction":{"enabled":false},"memory":{"enabled":false}
        }))),
        initial_active_tool_names: Some(vec!["task".into(), "read".into(), "update_plan".into()]),
        continuity: Some(ContinuityOptions {
            execution: false,
            checkpoints: false,
            background: false,
            ..ContinuityOptions::new(state)
        }),
        ..Default::default()
    })
    .await;
    harness
        .session
        .set_permission_mode(kiana_policy::PermissionMode::Workspace);
    let engine = harness.session.work_engine();
    let task = engine
        .create_with_contract(
            "context calibration",
            vec!["tests_passed:cargo test".into()],
            vec![],
            vec!["never remove checks".into()],
        )
        .await
        .unwrap();
    engine.focus(task.work_id).await.unwrap();
    harness.set_responses(vec![faux_text_response(OLD)]);
    harness
        .session
        .prompt("PRIVATE_ORIGINAL_GOAL".into(), PromptOptions::default())
        .await
        .unwrap();
    harness
}

fn proposal() -> FauxResponseStep {
    FauxResponseStep::message_factory(|input| async move {
        let output = input
            .context
            .as_context()
            .messages
            .iter()
            .rev()
            .find_map(|m| {
                let Message::ToolResult(result) = m else {
                    return None;
                };
                if result.tool_name != TOOL {
                    return None;
                }
                let UserContentBlock::Text(block) = result.content.first()? else {
                    return None;
                };
                assert!(!result.is_error, "{}", block.text);
                Some(serde_json::from_str::<serde_json::Value>(&block.text).unwrap())
            })
            .expect("peek result");
        let target = output["editable"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["excerpt"] == OLD)
            .expect("earlier assistant");
        let call = faux_tool_call(
            TOOL,
            serde_json::from_value(json!({
                "action":"propose","base":output["base"],
                "changes":[{"op":"delete","targets":[target["id"]],"reason":"已结束的讨论"}]
            }))
            .unwrap(),
        );
        faux_assistant_message(
            AssistantContentBlock::ToolCall(call),
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        )
    })
}

fn capture(sink: &Arc<Mutex<Vec<TranscriptContext>>>) -> FauxResponseStep {
    let sink = sink.clone();
    FauxResponseStep::message_factory(move |input| {
        sink.lock().unwrap().push(input.context);
        async { faux_assistant_message("done", Default::default()) }
    })
}

fn contains(request: &TranscriptContext, needle: &str) -> bool {
    request.as_context().messages.iter().any(|m| {
        matches!(m,Message::Assistant(a)
        if a.content.iter().any(|c|matches!(c,AssistantContentBlock::Text(t) if t.text==needle)))
    })
}

#[tokio::test]
async fn pm_peek_propose_byte_gate_undo_and_scope_switch() {
    common::run(async {
        for mode in ["shadow", "enforce"] {
            let state = tempfile::tempdir().unwrap();
            let h = harness(state.path(), mode, false).await;
            let s = &h.session;
            assert!(
                !s.subagent_parent_context()
                    .tools
                    .names()
                    .iter()
                    .any(|t| t == TOOL)
            );
            let wire = Arc::new(Mutex::new(Vec::new()));
            h.set_responses(vec![
                pm::call(TOOL, json!({"action":"peek"})),
                proposal(),
                capture(&wire),
            ]);
            s.prompt("LATEST_CONSTRAINT".into(), Default::default())
                .await
                .unwrap();
            let results = pm::results(&h, TOOL);
            assert_eq!(
                results.iter().map(|x| x.0).collect::<Vec<_>>(),
                vec![false, false],
                "{results:?}"
            );
            let shadow = s.context_shadow(Default::default()).unwrap();
            assert_eq!(shadow.is_enforced(), mode == "enforce");
            let info = shadow.edit_status().unwrap();
            let request = wire.lock().unwrap().last().unwrap().clone();
            assert_eq!(contains(&request, OLD), mode == "shadow");
            let body = common::json_text(&request).unwrap();
            assert!(body.contains("LATEST_CONSTRAINT") && body.contains("never remove checks"));
            let summary = execute_headless(s, "/context all").await.unwrap().unwrap();
            assert!(summary.contains("已结束的讨论"), "{summary}");
            let preview = execute_headless(s, "/context peek").await.unwrap().unwrap();
            assert!(preview.contains("latest-user") && !preview.contains("PRIVATE_ORIGINAL_GOAL"));
            if mode == "shadow" {
                assert!(info.entry_id.is_none() && s.undo_context_edit(None).is_err());
            } else {
                assert_eq!(
                    Peek::inspect(&request).unwrap().base,
                    info.diff.as_ref().unwrap().after
                );
                assert!(s.undo_context_edit(Some("stale")).is_err());
                let undo = format!("/context undo {}", info.entry_id.as_deref().unwrap());
                execute_headless(s, &undo).await.unwrap().unwrap();
                assert!(!s.context_shadow(Default::default()).unwrap().is_enforced());
                assert!(s.undo_context_edit(None).is_err());
                h.set_responses(vec![capture(&wire)]);
                s.prompt("continue".into(), Default::default())
                    .await
                    .unwrap();
                assert!(contains(wire.lock().unwrap().last().unwrap(), OLD));
            }
            let engine = s.work_engine();
            let b = engine.create("unrelated", vec![]).await.unwrap();
            engine.focus(b.work_id).await.unwrap();
            assert!(s.context_edit_status().is_none());
            assert!(
                !s.peek_context()
                    .unwrap()
                    .segments
                    .iter()
                    .any(|s| s.excerpt.as_deref() == Some(OLD))
            );
            engine.switch_to_agents().unwrap();
            assert!(s.get_tool_definition(TOOL).is_none());
            assert!(!s.get_active_tool_names().iter().any(|name| name == TOOL));
            assert!(!s.get_all_tools().iter().any(|tool| tool.name == TOOL));
            h.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn disabled_and_automatic_management_use_the_real_provider_and_keep_consent_separate() {
    common::run(async {
        for enabled in [false, true] {
            let state = tempfile::tempdir().unwrap();
            let h = harness(state.path(), "off", enabled).await;
            let s = &h.session;
            assert!(s.get_tool_definition(TOOL).is_none());
            let wire = Arc::new(Mutex::new(Vec::new()));
            let mut replies = Vec::new();
            if !enabled {
                assert!(
                    s.peek_context()
                        .unwrap()
                        .segments
                        .iter()
                        .all(|segment| { !segment.editable && segment.excerpt.is_none() })
                );
            }
            if enabled {
                replies.push(FauxResponseStep::message_factory(move |input| async move {
                    assert_eq!(input.model.id, "side");
                    let text = common::json_text(&input.context).unwrap();
                    assert!(
                        text.contains(OLD)
                            && !text.contains("PRIVATE_ORIGINAL_GOAL")
                            && !text.contains("LATEST_CONSTRAINT")
                    );
                    assert!(!text.contains("toolsAdded"));
                    faux_assistant_message(
                        r#"{"edits":[{"op":"delete","targets":[0],"reason":"过期"}]}"#,
                        Default::default(),
                    )
                }));
            }
            replies.push(capture(&wire));
            h.set_responses(replies);
            s.prompt("LATEST_CONSTRAINT".into(), Default::default())
                .await
                .unwrap();
            let request = wire.lock().unwrap().last().unwrap().clone();
            assert_eq!(contains(&request, OLD), !enabled);
            assert_eq!(s.context_edit_status().is_some(), enabled);
            if enabled {
                let view = s.context_edit_status().unwrap();
                assert!(view.manager && view.enforced && view.usage.is_some());
                s.undo_context_edit(None).unwrap();
                h.set_responses(vec![capture(&wire)]);
                s.prompt("restored".into(), Default::default())
                    .await
                    .unwrap();
                assert!(contains(wire.lock().unwrap().last().unwrap(), OLD));
            }
            h.cleanup();
        }
    })
    .await;
}
