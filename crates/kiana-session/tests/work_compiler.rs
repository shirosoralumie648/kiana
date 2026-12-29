//! Request-boundary checks for the Work context compiler using the faux provider.
use crate::common;
use crate::large_stack;

use std::sync::{Arc, Mutex};

use common::*;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{FauxModelDefinition, FauxResponseStep, faux_assistant_message};
use kiana_ai::types::{Message, StopReason};
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session::continuity::ContinuityOptions;
use serde_json::json;

fn settings() -> kiana_config::settings::Settings {
    settings_from_json(json!({
        "work": {"context": {"compiler": "on"}},
        "compaction": {"enabled": false}
    }))
}

#[test]
fn work_switch_keeps_provider_system_prefix_and_private_history_isolated() {
    large_stack::run(|| async {
        let state = tempfile::tempdir().expect("continuity directory");
        let harness = create_harness(HarnessOptions {
            settings: Some(settings()),
            continuity: Some(ContinuityOptions {
                execution: false,
                checkpoints: false,
                background: false,
                ..ContinuityOptions::new(&state.path().join("continuity"))
            }),
            ..Default::default()
        })
        .await;
        let captured = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&captured);
        let response = FauxResponseStep::message_factory(move |input| {
            let sink = Arc::clone(&sink);
            async move {
                let context = input.context.as_context();
                let system = match context.messages.first() {
                    Some(Message::System(system)) => system,
                    other => panic!("first provider message must be system: {other:?}"),
                };
                let prefix = serde_json::to_vec(system).unwrap();
                let request = common::json_text(&context.messages).unwrap();
                sink.lock().unwrap().push((prefix, request));
                faux_assistant_message("ok", Default::default())
            }
        });
        harness.set_responses(vec![response.clone(), response.clone(), response]);
        let engine = harness.session.work_engine();
        let a = engine
            .create("A objective", Vec::new())
            .await
            .expect("work A");
        let b = engine
            .create("B objective", Vec::new())
            .await
            .expect("work B");
        engine.focus(a.work_id).await.expect("focus A");
        harness
            .session
            .prompt("A_PRIVATE_CANARY".into(), PromptOptions::default())
            .await
            .expect("A1");
        engine.focus(b.work_id).await.expect("focus B");
        harness
            .session
            .prompt("B_PRIVATE_SECRET".into(), PromptOptions::default())
            .await
            .expect("B");
        engine.focus(a.work_id).await.expect("return A");
        harness
            .session
            .prompt("A follow-up".into(), PromptOptions::default())
            .await
            .expect("A2");

        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), 3, "all three turns must reach the provider");
        assert_eq!(
            requests[0].0, requests[1].0,
            "system prefix changed from A to B"
        );
        assert_eq!(
            requests[0].0, requests[2].0,
            "system prefix changed after returning to A"
        );
        for (index, (prefix, _)) in requests.iter().enumerate() {
            let system = String::from_utf8_lossy(prefix);
            for section in ["mode_contract", "rules", "environment", "output_language"] {
                assert!(
                    system.contains(section),
                    "request {index} missing {section}"
                );
            }
        }
        assert!(
            !requests[1].1.contains("A_PRIVATE_CANARY"),
            "A content leaked into B"
        );
        assert!(
            requests[1].1.contains("B_PRIVATE_SECRET"),
            "test must actually send B marker"
        );
        assert!(
            requests[2].1.contains("A_PRIVATE_CANARY"),
            "A history must be retained"
        );
        assert!(!requests[0].1.contains("B_PRIVATE_SECRET"));
        assert!(
            !requests[2].1.contains("B_PRIVATE_SECRET"),
            "B content leaked into A"
        );
        drop(requests);
        harness.cleanup();
    });
}

#[test]
fn compiler_failure_rejects_before_provider_dispatch() {
    large_stack::run(|| async {
        let state = tempfile::tempdir().expect("continuity directory");
        let harness = create_harness(HarnessOptions {
            models: Some(vec![FauxModelDefinition {
                id: "tiny-work-window".into(),
                context_window: Some(100),
                max_tokens: Some(16),
                ..Default::default()
            }]),
            settings: Some(settings()),
            continuity: Some(ContinuityOptions {
                execution: false,
                checkpoints: false,
                background: false,
                ..ContinuityOptions::new(&state.path().join("continuity"))
            }),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .work_engine()
            .create("tiny window objective", Vec::new())
            .await
            .expect("work");
        harness
            .session
            .work_engine()
            .focus(work.work_id)
            .await
            .expect("focus");
        harness.set_responses(vec![faux_text_response("must not be sent")]);
        let prompt_result = harness
            .session
            .prompt("test compiler failure".into(), PromptOptions::default())
            .await;
        let errors: Vec<_> = harness
            .events_of_type("message_end")
            .into_iter()
            .filter_map(|event| match event {
                AgentSessionEvent::MessageEnd {
                    message: AgentMessage::Standard(Message::Assistant(message)),
                } if message.stop_reason == StopReason::Error => message.error_message,
                _ => None,
            })
            .collect();
        let reason = format!("{prompt_result:?} {errors:?}");
        assert!(
            reason.contains("Work 上下文编译失败，请求未发送。"),
            "must fail in compiler, not a generic precheck: {reason}"
        );
        assert_eq!(
            harness.faux.state().call_count(),
            0,
            "failed compilation must not dispatch"
        );
        assert_eq!(harness.get_pending_response_count(), 1);
        harness.cleanup();
    });
}

fn append_exchange(harness: &Harness, i: usize) {
    use kiana_ai::types::{
        AssistantContentBlock, AssistantMessage, TextContent, ToolCall, ToolResultMessage,
        UserContentBlock,
    };
    let id = format!("call_{i}");
    harness.append_session_message(AgentMessage::Standard(Message::Assistant(
        AssistantMessage {
            content: vec![AssistantContentBlock::ToolCall(ToolCall {
                id: id.clone(),
                name: "task".into(),
                arguments: Default::default(),
                kind_tool_call: Default::default(),
                thought_signature: None,
                namespace: None,
                arguments_error: None,
            })],
            stop_reason: StopReason::ToolUse,
            ..Default::default()
        },
    )));
    harness.append_session_message(AgentMessage::Standard(Message::ToolResult(
        ToolResultMessage {
            role: Default::default(),
            tool_call_id: id,
            tool_name: "task".into(),
            content: vec![UserContentBlock::Text(TextContent {
                kind_text: Default::default(),
                text: format!("observation-{i:02}-{}", "alpha beta gamma ".repeat(180)),
                text_signature: None,
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: i as i64,
            duration_ms: None,
        },
    )));
}

async fn measured_run(mode: &str) -> (u64, u64) {
    use kiana_ai::types::{TranscriptContext, UserContentBlock};
    use kiana_session::subagent::WorkId;
    use kiana_session_core::session_manager::{SessionEntry, SessionManager};
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let manager = SessionManager::create(cwd, Some(cwd), None).unwrap();
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(temp),
        session_manager: Some(manager),
        models: Some(vec![FauxModelDefinition {
            id: "test-worker".into(),
            context_window: Some(64000),
            ..Default::default()
        }]),
        settings: Some(settings_from_json(json!({
            "work":{"context":{"compiler":mode}}, "compaction":{"enabled":false}
        }))),
        ..Default::default()
    })
    .await;
    harness.session.set_active_work(Some(WorkId(1)));
    // Faux computes cache_read from the actual common prefix, overwriting
    // any usage set in the response factory. Enable its per-session cache.
    harness.agent.set_session_id(Some("compiler-prefix".into()));
    let requests = Arc::new(Mutex::new(Vec::<TranscriptContext>::new()));
    let sink = Arc::clone(&requests);
    let reply = FauxResponseStep::message_factory(move |input| {
        let sink = Arc::clone(&sink);
        async move {
            let mut requests = sink.lock().unwrap();
            let message = faux_assistant_message("complete", Default::default());
            requests.push(input.context);
            message
        }
    });
    harness.set_responses(vec![reply.clone(), reply]);
    harness
        .session
        .prompt("start".into(), PromptOptions::default())
        .await
        .unwrap();
    for i in 0..20 {
        append_exchange(&harness, i);
    }
    harness
        .session
        .prompt("LATEST_CONSTRAINT_KEEP".into(), PromptOptions::default())
        .await
        .unwrap();
    let requests = Arc::try_unwrap(requests)
        .map_or_else(|a| a.lock().unwrap().clone(), |m| m.into_inner().unwrap());
    assert_eq!(requests.len(), 2);
    let view = &requests[1].as_context().messages;
    let body = json_text(view).unwrap();
    assert!(body.contains("LATEST_CONSTRAINT_KEEP") && body.contains("observation-19-"));
    let mut count = 0;
    for message in view {
        let Message::ToolResult(result) = message else {
            continue;
        };
        assert_eq!(result.tool_call_id, format!("call_{count}"));
        let UserContentBlock::Text(text) = &result.content[0] else {
            panic!("missing observation")
        };
        if mode == "on" && count < 17 {
            assert!(
                text.text.starts_with("[archive artifact://") && text.text.len() <= 200,
                "{}",
                text.text.len()
            );
            let uri = text.text.split_whitespace().nth(1).unwrap();
            let restored = harness
                .session
                .artifact_store()
                .unwrap()
                .read(uri.strip_prefix("artifact://").unwrap())
                .unwrap();
            assert!(restored.starts_with(&format!("observation-{count:02}-")));
        } else {
            assert!(text.text.starts_with(&format!("observation-{count:02}-")));
        }
        count += 1;
    }
    assert_eq!(count, 20);
    let entries = harness.session_entries();
    let reports: Vec<_> = entries
        .iter()
        .filter_map(|e| match e {
            SessionEntry::Custom(c) if c.custom_type == "kiana.work.compile" => c.data.as_ref(),
            _ => None,
        })
        .collect();
    let hits = harness.session.get_session_stats().tokens.cache_read as u64;
    if mode == "off" {
        assert!(reports.is_empty());
    } else {
        assert_eq!(reports.len(), 2);
        let last = reports.last().unwrap();
        assert_eq!(last["report"]["strategy"], "C1");
        assert_eq!(last["masked"], 17);
        assert_eq!(last["report"]["cached_input_tokens"], hits);
        assert!(
            last["estimatedAfter"].as_u64().unwrap() < last["estimatedBefore"].as_u64().unwrap()
        );
    }
    let actual = view
        .iter()
        .map(|m| {
            kiana_session_core::compaction::estimate_tokens(&AgentMessage::Standard(m.clone()))
        })
        .sum();
    eprintln!("work compiler {mode}: {actual} tokens, {hits} cached");
    harness.cleanup();
    (actual, hits)
}

#[test]
fn c1_only_masks_complete_old_exchanges_and_shadow_leaves_them_intact() {
    large_stack::run(|| async {
        let off = measured_run("off").await;
        let shadow = measured_run("shadow").await;
        let on = measured_run("on").await;
        assert!(on.0 < off.0 && on.0 < shadow.0);
        assert!(on.1 >= off.1 && on.1 > 0);
    });
}

fn reports(harness: &Harness) -> Vec<serde_json::Value> {
    harness
        .session_entries()
        .into_iter()
        .filter_map(|entry| match entry {
            kiana_session_core::session_manager::SessionEntry::Custom(c)
                if c.custom_type == "kiana.work.compile" =>
            {
                c.data
            }
            _ => None,
        })
        .collect()
}

#[test]
fn advanced_strategies_require_matching_endpoint_and_admission() {
    use kiana_session::work_d2::{
        CompletionCap, ContextStrategy::*, EffectiveThinking, ModelTierProfile, PhysicalEndpointId,
    };
    large_stack::run(|| async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings()),
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_active_work(Some(kiana_session::subagent::WorkId(1)));
        harness
            .agent
            .set_thinking_level(kiana_ai::types::ModelThinkingLevel::Off);
        let model = harness.get_model(None).unwrap();
        let endpoint = format!("{}/{}", model.provider, model.id);
        let mut tier = ModelTierProfile {
            endpoint: PhysicalEndpointId("a-different-model".into()),
            thinking: EffectiveThinking::Off,
            admitted: [C1Masking, C2ReFold].into_iter().collect(),
            context_window: 64_000,
            completion: CompletionCap::Shared(64_000),
            max_thinking_reserve: 0,
            min_visible_output: 512,
        };
        let steps = [
            (C2ReFold, "C1"),
            (C3Sch, "C1"),
            (C2ReFold, "C2_ReFold"),
            (C3Sch, "C3_SCH"),
        ];
        harness.set_responses(vec![faux_text_response("done"); steps.len()]);
        for (i, (choice, expected)) in steps.into_iter().enumerate() {
            if i == 1 {
                tier.endpoint = PhysicalEndpointId(endpoint.clone());
            }
            if i == 3 {
                tier.admitted.insert(C3Sch);
            }
            harness
                .session
                .set_work_context_profile(Some((tier.clone(), choice)));
            harness
                .session
                .prompt(format!("strategy {i}"), PromptOptions::default())
                .await
                .unwrap();
            let recorded = reports(&harness);
            assert_eq!(recorded.len(), i + 1, "trial {i}: {recorded:?}");
            assert_eq!(recorded[i]["report"]["strategy"], expected);
        }
        harness.cleanup();
    });
}

#[test]
fn enforcement_rejects_missing_or_altered_faux_requests() {
    use kiana_ai::types::{Context, TranscriptContext, UserContent, UserMessage, UserRole};
    large_stack::run(|| async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings()),
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_active_work(Some(kiana_session::subagent::WorkId(1)));
        harness.set_responses(vec![faux_text_response("must not send")]);
        let model = harness.get_model(None).unwrap();
        let empty = TranscriptContext::from_normalized(Context {
            system_prompt: None,
            messages: Vec::new(),
            tools: None,
        });
        let error = harness.agent.stream_function()(model, empty, None)
            .await
            .err()
            .expect("missing grant");
        assert!(error.to_string().contains("ContextAttestationMissing"));
        harness
            .agent
            .set_transform_context(Some(Arc::new(|mut messages, _| {
                Box::pin(async move {
                    messages.push(AgentMessage::Standard(Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Text("altered after preparation".into()),
                        timestamp: 42,
                    })));
                    messages
                })
            })));
        let _ = harness
            .session
            .prompt("normal".into(), PromptOptions::default())
            .await;
        assert_eq!(
            harness.session.last_context_error().unwrap().name(),
            "ContextAttestationMismatch"
        );
        assert_eq!(harness.faux.state().call_count(), 0);
        assert_eq!(harness.get_pending_response_count(), 1);
        assert!(reports(&harness).is_empty());
        harness.cleanup();
    });
}

#[test]
fn worker_and_reviewer_compile_only_their_own_assignment() {
    use kiana_session::{
        agent_definition::builtin_agent_definitions,
        subagent::{SubagentTerminal, WorkId},
    };
    large_stack::run(|| async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings()),
            ..Default::default()
        })
        .await;
        harness.session.set_active_work(Some(WorkId(1)));
        harness.set_responses(vec![faux_text_response("private response")]);
        harness
            .session
            .prompt("PARENT_ONLY_CANARY".into(), PromptOptions::default())
            .await
            .unwrap();
        for (index, name) in ["general-purpose", "reviewer"].into_iter().enumerate() {
            let definition = builtin_agent_definitions()
                .into_iter()
                .find(|a| a.name == name)
                .unwrap();
            let response = FauxResponseStep::message_factory(|input| async move {
                let payload = json_text(&input.context.as_context().messages).unwrap();
                assert!(payload.contains("CHILD_ASSIGNMENT"));
                assert!(!payload.contains("PARENT_ONLY_CANARY"));
                faux_assistant_message("done", Default::default())
            });
            harness.set_responses(vec![response]);
            let result = harness
                .session
                .spawn_subagent(definition, Default::default(), "CHILD_ASSIGNMENT", None)
                .await
                .unwrap();
            assert_eq!(
                result.terminal.terminal,
                SubagentTerminal::Completed,
                "{name}"
            );
            let records = reports(&harness);
            assert_eq!(records.len(), index + 2, "{name}: {records:?}");
            assert_eq!(records.last().unwrap()["purpose"], "SubagentTurn");
            assert_eq!(records.last().unwrap()["mode"], "on");
        }
        harness.cleanup();
    });
}

#[test]
fn pm_recovers_only_its_own_compacted_observations() {
    use kiana_ai::providers::faux::{FauxAssistantMessageOptions, faux_tool_call};
    use kiana_ai::types::AssistantContentBlock;
    use kiana_session::subagent::WorkId;
    use kiana_session_core::session_manager::SessionManager;
    large_stack::run(|| async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_str().unwrap();
        let manager = SessionManager::create(cwd, Some(cwd), None).unwrap();
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".into(), "read".into()]),
            temp_dir: Some(temp),
            session_manager: Some(manager),
            settings: Some(settings_from_json(json!({
                "work": {"context": {"compiler": "on"}},
                "compaction": {"enabled": false, "keepRecentTokens": 128}
            }))),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(kiana_policy::PermissionMode::Workspace);
        session.set_active_work(Some(WorkId(1)));
        harness.set_responses(vec![faux_text_response("ready")]);
        session
            .prompt("collect observations".into(), PromptOptions::default())
            .await
            .unwrap();
        for id in 0..12 {
            append_exchange(&harness, id);
        }
        harness.set_responses(vec![faux_text_response("new turn")]);
        session
            .prompt("move on".into(), PromptOptions::default())
            .await
            .unwrap();
        harness.set_responses(vec![faux_text_response("summary without the answer"); 8]);
        let compacted = session.compact(None).await.unwrap();
        let marker = compacted
            .summary
            .lines()
            .find(|line| line.starts_with("[archive "))
            .expect("history handle");
        assert!(marker.len() <= 200 && marker.contains("source=history:"));
        let uri = marker.split_whitespace().nth(1).unwrap().to_owned();
        let report = session.context_report(Default::default()).unwrap();
        assert!(report.archived.iter().any(|e| e.uri == uri && e.tokens > 0));
        let ask = FauxResponseStep::message_factory(|input| async move {
            let request = json_text(&input.context.as_context().messages).unwrap();
            assert!(
                !request.contains("observation-00-"),
                "the model must retrieve the missing detail"
            );
            let start = request
                .rfind("[archive artifact://")
                .expect("visible archive notice");
            let handle = request[start..].split_whitespace().nth(1).unwrap();
            let call = faux_tool_call(
                "peek_artifact",
                serde_json::from_value(json!({"receipt_id":handle,"offset":0,"limit":1024}))
                    .unwrap(),
            );
            faux_assistant_message(
                AssistantContentBlock::ToolCall(call),
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::ToolUse),
                    ..Default::default()
                },
            )
        });
        let answer = FauxResponseStep::message_factory(|input| async move {
            let messages = &input.context.as_context().messages;
            let found = messages
                .iter()
                .rev()
                .find_map(|m| match m {
                    Message::ToolResult(r) if r.tool_name == "peek_artifact" => {
                        Some(kiana_session_core::compaction::pruning::tool_result_text(r))
                    }
                    _ => None,
                })
                .expect("PM invoked the archive tool");
            let value = found
                .split_whitespace()
                .find(|t| t.starts_with("observation-"))
                .unwrap_or_else(|| panic!("retrieval failed: {found}"));
            faux_assistant_message(value.to_string(), Default::default())
        });
        harness.set_responses(vec![ask, answer]);
        session
            .prompt(
                "what was the very first observation?".into(),
                PromptOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            get_message_text(session.messages().last().unwrap()),
            "observation-00-alpha"
        );
        session.set_active_work(Some(WorkId(2)));
        assert!(session.archived_output_page(&uri, 1).is_err());
        assert!(
            !session
                .context_report(Default::default())
                .unwrap()
                .archived
                .iter()
                .any(|e| e.uri == uri)
        );
        let denied = faux_tool_response(
            faux_tool_call(
                "peek_artifact",
                serde_json::from_value(json!({"receipt_id":uri})).unwrap(),
            ),
            StopReason::ToolUse,
        );
        harness.set_responses(vec![denied, faux_text_response("not available")]);
        session
            .prompt("inspect foreign archive".into(), PromptOptions::default())
            .await
            .unwrap();
        let entries = session.messages();
        let refusal = entries.iter().rev().find(|m| {
            matches!(m, AgentMessage::Standard(Message::ToolResult(r)) if r.tool_name == "peek_artifact")
        }).unwrap();
        assert!(matches!(refusal, AgentMessage::Standard(Message::ToolResult(r)) if r.is_error));
        assert!(!get_message_text(refusal).contains("observation-00-"));
        harness.cleanup();
    });
}

/// Text-only models receive placeholders instead of images. The Work compiler
/// must budget the projected request: a raw image-bearing transcript that does
/// not fit must still dispatch when the projected placeholders do fit.
#[test]
fn compiler_budgets_projected_images_for_text_only_models() {
    use kiana_ai::types::{ImageContent, ImageKind, ModelInputModality, TranscriptContext};
    use kiana_session::subagent::WorkId;

    const TINY_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
    const IMAGES: usize = 3;
    const IMAGE_TOKENS: u64 = 1_200;
    const WINDOW_MARGIN: u64 = 512;
    // `OUTPUT_RESERVE_TOKENS` (1024) plus the minimum visible output token.
    const OUTPUT_RESERVE: u64 = 1_025;
    const PLACEHOLDER: &str = "当前模型看不到";

    fn image_settings() -> kiana_config::settings::Settings {
        settings_from_json(json!({
            "work": {"context": {"compiler": "on"}},
            "compaction": {"enabled": false},
            "images": {"autoResize": false}
        }))
    }

    fn prompt_with_images() -> PromptOptions {
        PromptOptions {
            images: Some(
                (0..IMAGES)
                    .map(|_| ImageContent {
                        kind_image: ImageKind::Image,
                        data: TINY_PNG.to_string(),
                        mime_type: "image/png".to_string(),
                    })
                    .collect(),
            ),
            ..Default::default()
        }
    }

    async fn run_image_turn(window: u64, requests: Arc<Mutex<Vec<TranscriptContext>>>) -> Harness {
        let harness = create_harness(HarnessOptions {
            models: Some(vec![FauxModelDefinition {
                id: "text-only-work".into(),
                input: Some(vec![ModelInputModality::Text]),
                context_window: Some(window),
                max_tokens: Some(16),
                ..Default::default()
            }]),
            settings: Some(image_settings()),
            ..Default::default()
        })
        .await;
        harness.session.set_active_work(Some(WorkId(1)));
        let sink = Arc::clone(&requests);
        let reply = FauxResponseStep::message_factory(move |input| {
            let sink = Arc::clone(&sink);
            async move {
                sink.lock().unwrap().push(input.context);
                faux_assistant_message("ok", Default::default())
            }
        });
        harness.set_responses(vec![reply]);
        harness
            .session
            .prompt("look at these".into(), prompt_with_images())
            .await
            .expect("prompt");
        harness
    }

    large_stack::run(|| async {
        // Phase 1: measure the request a text-only model actually receives.
        let projected_requests = Arc::new(Mutex::new(Vec::<TranscriptContext>::new()));
        let measured = run_image_turn(64_000, Arc::clone(&projected_requests)).await;
        assert_eq!(measured.faux.state().call_count(), 1);
        let projected_requests = projected_requests.lock().unwrap().clone();
        assert_eq!(projected_requests.len(), 1, "one request per turn");
        let projected = projected_requests[0].as_context().messages.clone();
        let projected_tokens: u64 = projected
            .iter()
            .map(|message| {
                kiana_session_core::compaction::estimate_tokens(&AgentMessage::Standard(
                    message.clone(),
                ))
            })
            .sum();
        let body = json_text(&projected).unwrap();
        assert_eq!(
            body.matches(PLACEHOLDER).count(),
            IMAGES,
            "text-only models must see one placeholder per image: {body}"
        );
        assert!(
            !body.contains(TINY_PNG),
            "image payload leaked into a text-only request"
        );
        measured.cleanup();

        // Phase 2: the window fits the projected request but not the raw images.
        let input_limit = projected_tokens + WINDOW_MARGIN;
        let window = input_limit + OUTPUT_RESERVE;
        let unprojected_tokens = projected_tokens + IMAGES as u64 * IMAGE_TOKENS;
        assert!(
            unprojected_tokens > input_limit,
            "fixture must exceed the compiler budget before projection"
        );
        let captured = Arc::new(Mutex::new(Vec::<TranscriptContext>::new()));
        let tight = run_image_turn(window, Arc::clone(&captured)).await;
        let errors: Vec<_> = tight
            .events_of_type("message_end")
            .into_iter()
            .filter_map(|event| match event {
                AgentSessionEvent::MessageEnd {
                    message: AgentMessage::Standard(Message::Assistant(message)),
                } if message.stop_reason == StopReason::Error => message.error_message,
                _ => None,
            })
            .collect();
        assert!(
            !format!("{errors:?}").contains("Work 上下文编译失败"),
            "compiler must budget the projected request, not raw images: {errors:?}"
        );
        assert_eq!(
            tight.faux.state().call_count(),
            1,
            "projected request fits the window and must dispatch"
        );
        let captured = captured.lock().unwrap().clone();
        assert_eq!(captured.len(), 1);
        let sent = json_text(&captured[0].as_context().messages).unwrap();
        assert_eq!(sent.matches(PLACEHOLDER).count(), IMAGES);
        assert!(!sent.contains(TINY_PNG));
        tight.cleanup();
    });
}
