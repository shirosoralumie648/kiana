//! W-01：模型可见 `task` 工具垂直切片（ADR-007）。

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{JsonObject, StopReason};
use kiana_ai::utils::transcript::get_current_system_prompt;
use kiana_resources::system_prompt::OutputLanguage;
use kiana_session::agent_session::PromptOptions;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::WorkStore;
use serde_json::json;

fn tool_call_message(name: &str, arguments: serde_json::Value) -> FauxResponseStep {
    let arguments: JsonObject = serde_json::from_value(arguments).expect("object");
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call(name, arguments),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn text_message(text: &str) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(text, Default::default()))
}

fn work_continuity(state_dir: &std::path::Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn tool_result_text(harness: &Harness, name: &str) -> String {
    get_message_text(&kiana_agent_core::types::AgentMessage::Standard(
        kiana_ai::types::Message::ToolResult(get_tool_result(harness, name)),
    ))
}

#[tokio::test]
async fn task_is_registered_and_active_by_default() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        assert!(
            harness.session.get_tool_definition("task").is_some(),
            "task definition must exist"
        );
        assert!(
            harness
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "task"),
            "task family must be active by default in new sessions (WP-D1-S5)"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn task_tool_advertises_builtin_subagent_types_and_keeps_custom_names() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let definition = harness
            .session
            .get_tool_definition("task")
            .expect("task definition");

        let subagent_type = &definition.parameters["properties"]["subagent_type"];
        assert_eq!(subagent_type["type"], "string");
        // 自定义 agent 定义（.kiana/agents/*.md 等）是受支持的运行时来源，因此
        // subagent_type 不能收窄成 enum，否则合法自定义名字会被 schema 拒绝。
        assert!(
            subagent_type.get("enum").is_none(),
            "subagent_type must stay a free string for custom agent profiles: {subagent_type}"
        );
        let description = subagent_type["description"]
            .as_str()
            .expect("subagent_type description");
        for (name, purpose) in [
            ("general-purpose", "inherited tool set"),
            ("explore", "codebase search"),
            ("plan", "implementation planning"),
            ("reviewer", "severity-tagged findings"),
        ] {
            assert!(
                description.contains(name),
                "missing built-in `{name}` in: {description}"
            );
            assert!(
                description.contains(purpose),
                "missing purpose of `{name}` in: {description}"
            );
        }

        // prompt_snippet 保持一行，但必须让模型知道存在多种子代理类型。
        let snippet = definition.prompt_snippet.expect("prompt snippet");
        for name in ["general-purpose", "explore", "plan", "reviewer"] {
            assert!(
                snippet.contains(name),
                "prompt snippet does not advertise `{name}`: {snippet}"
            );
        }

        // 指南说明按任务性质选类型。
        let guidelines = definition.prompt_guidelines.expect("prompt guidelines");
        assert!(
            guidelines.iter().any(|guideline| {
                guideline.contains("explore")
                    && guideline.contains("plan")
                    && guideline.contains("reviewer")
            }),
            "guidelines must explain how to pick subagent_type: {guidelines:?}"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn custom_agent_definition_is_a_legal_subagent_type() {
    run(async {
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&prompts);
        let stream = kiana_session::agent_session::stream_simple_stream_fn();
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".to_string(), "read".to_string()]),
            settings: Some(settings_from_json(json!({"output_language": "ja"}))),
            stream_fn: Some(Arc::new(move |model, context, options| {
                recorded
                    .lock()
                    .unwrap()
                    .push(get_current_system_prompt(&context.0.messages));
                stream(model, context, options)
            })),
            ..Default::default()
        })
        .await;
        // 项目级自定义 agent 定义是公开用法；task 的 subagent_type 必须能选到它。
        let agents_dir = harness.temp_dir.path().join(".kiana").join("agents");
        std::fs::create_dir_all(&agents_dir).expect("agents dir");
        std::fs::write(
            agents_dir.join("helper.md"),
            "---\nname: helper\ndescription: Custom helper agent\ntools: [read]\n---\n\
             You are a custom helper. Report findings without modifying files.\n",
        )
        .expect("custom agent");

        std::fs::write(harness.temp_dir.path().join("acceptance.txt"), "ok")
            .expect("acceptance fixture");
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description": "custom agent",
                    "prompt": "Report the fixture state in one line.",
                    "subagent_type": "helper",
                    "acceptance_criteria": ["file:acceptance.txt exists"],
                }),
            ),
            text_message("custom child result"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let result = get_tool_result(&harness, "task");
        assert!(!result.is_error, "{result:?}");
        let details = result.details.expect("task details");
        assert_eq!(details["agent"], "helper");
        assert_eq!(details["status"], "success");
        let prompts = prompts.lock().unwrap();
        let child_prompt = prompts
            .iter()
            .find(|prompt| prompt.contains("You are a custom helper."))
            .expect("custom task system prompt");
        assert_eq!(child_prompt.matches("You are a custom helper.").count(), 1);
        assert_eq!(child_prompt.matches("<output_language>").count(), 1);
        assert!(child_prompt.contains(&OutputLanguage::from("ja").system_rule()));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn model_can_delegate_to_a_named_subagent_and_the_parent_records_it() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(
                ["task", "read", "bash", "edit", "write"]
                    .into_iter()
                    .map(ToString::to_string)
                    .collect(),
            ),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        assert!(
            harness
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "task"),
            "task must be active when explicitly selected"
        );
        // 子代理不能再次调用 task。
        assert!(
            !harness
                .session
                .subagent_parent_context()
                .tools
                .names()
                .iter()
                .any(|name| name == "task"),
            "subagent tool pool must exclude task"
        );

        std::fs::write(harness.temp_dir.path().join("acceptance.txt"), "ok")
            .expect("acceptance fixture");
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description": "inspect fixture",
                    "prompt": "Report the fixture state in one line.",
                    "subagent_type": "general-purpose",
                    "acceptance_criteria": ["file:acceptance.txt exists"],
                }),
            ),
            text_message("child result"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let result = get_tool_result(&harness, "task");
        assert!(!result.is_error, "{result:?}");
        let text = tool_result_text(&harness, "task");
        assert!(text.contains("child result"), "task result: {text}");
        let details = result.details.expect("task details");
        assert_eq!(details["agent"], "general-purpose");
        assert_eq!(details["persisted"], true);
        assert_eq!(details["status"], "success");
        let work_id = details["workId"].as_i64().expect("work id");

        // 父会话追加 spawn 条目，Worker 树可从会话文件重建。
        let spawn_entries: Vec<_> = harness
            .session_entries()
            .into_iter()
            .filter_map(|entry| match entry {
                kiana_session_core::session_manager::SessionEntry::Custom(custom)
                    if custom.custom_type == "kiana.subagent.spawned" =>
                {
                    Some(custom)
                }
                _ => None,
            })
            .collect();
        assert_eq!(spawn_entries.len(), 1, "expected one spawn entry");
        let link = spawn_entries[0].data.clone().expect("spawn link data");
        assert_eq!(link["agent"], "general-purpose");
        assert!(
            link["childSessionId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "spawn link must carry the child session id: {link}"
        );

        // Work 账本有 profile hash 与 parent turn。
        let store = harness.session.durable_work_store().expect("work store");
        let records = store
            .list_for_session(&harness.session.session_id())
            .await
            .expect("list work records");
        let record = records
            .iter()
            .find(|record| record.work_id.0 == work_id)
            .unwrap_or_else(|| panic!("work {work_id} not in ledger: {records:?}"));
        assert_eq!(record.request.profile, "general-purpose");
        assert!(
            record
                .request
                .profile_hash
                .as_deref()
                .is_some_and(|hash| hash.len() == 64),
            "profile hash missing: {:?}",
            record.request.profile_hash
        );
        assert!(
            record.parent_turn_id.is_some(),
            "WorkRecord.parentTurnId must be recorded"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn delegated_subagent_is_attested_under_a_non_faux_provider() {
    run(async {
        // 非 faux provider 下，主请求与子代理请求都必须携带 attestation；
        // 子代理若仍用裸 streamSimple，会在 provider 前被拒绝。
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            provider: Some("mock-provider".to_string()),
            with_configured_auth: Some(true),
            initial_active_tool_names: Some(vec!["task".to_string()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        std::fs::write(harness.temp_dir.path().join("acceptance.txt"), "ok")
            .expect("acceptance fixture");
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description": "inspect fixture",
                    "prompt": "Report the fixture state in one line.",
                    "subagent_type": "general-purpose",
                    "acceptance_criteria": ["file:acceptance.txt exists"],
                }),
            ),
            text_message("child attested"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let result = get_tool_result(&harness, "task");
        assert!(!result.is_error, "{result:?}");
        let text = tool_result_text(&harness, "task");
        assert!(text.contains("child attested"), "task result: {text}");
        assert!(
            harness.session.last_context_error().is_none(),
            "unexpected typed context error: {:?}",
            harness.session.last_context_error()
        );
        // 父请求 + 子代理请求 + 父收尾请求。
        assert_eq!(harness.faux.state().call_count(), 3);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn background_requests_without_continuity_return_an_explicit_error() {
    run(async {
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".to_string()]),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description": "background",
                    "prompt": "do work",
                    "run_in_background": true,
                    "acceptance_criteria": ["file:acceptance.txt exists"],
                }),
            ),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let result = get_tool_result(&harness, "task");
        assert!(result.is_error);
        assert!(
            tool_result_text(&harness, "task").contains("background work requires continuity"),
            "background requests must fail explicitly, not silently run in the foreground"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn background_delegation_returns_work_identity_and_runs_to_terminal() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".to_string()]),
            continuity: Some(ContinuityOptions {
                background: true,
                ..work_continuity(&state.path().join("continuity"))
            }),
            ..Default::default()
        })
        .await;
        let session_id = harness.session.session_id();
        std::fs::write(harness.temp_dir.path().join("acceptance.txt"), "ok")
            .expect("acceptance fixture");

        // 父/子共享同一个 faux 队列；工厂按上下文里的标记决定返回谁的内容，
        // 避免后台子代理与父代理抢下一条脚本响应。
        let dispatch = FauxResponseStep::message_factory(|input| async move {
            let text = common::json_text(&input.context).unwrap_or_default();
            if text.contains("child task marker") {
                faux_assistant_message("child finished", Default::default())
            } else {
                faux_assistant_message("parent finished", Default::default())
            }
        });
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description": "background",
                    "prompt": "child task marker: do work",
                    "run_in_background": true,
                    "acceptance_criteria": ["file:acceptance.txt exists"],
                }),
            ),
            dispatch.clone(),
            dispatch.clone(),
            dispatch.clone(),
            dispatch,
        ]);

        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let result_text = tool_result_text(&harness, "task");
        assert!(
            result_text.contains("queued in the background"),
            "{result_text}"
        );
        let details = get_tool_result(&harness, "task").details.expect("details");
        assert_eq!(details["background"], json!(true));
        assert!(
            details["taskId"]
                .as_str()
                .is_some_and(|id| id.starts_with("task_"))
        );
        let work_id = details["workId"].as_i64().expect("work id");

        // 等 Work 账本落定（后台任务在常驻 LocalSet 上完成）。
        let store = harness.session.durable_work_store().expect("work store");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let record = loop {
            let records = store
                .list_for_session(&session_id)
                .await
                .expect("list works");
            if let Some(record) = records
                .into_iter()
                .find(|record| record.work_id.0 == work_id && record.is_terminal())
            {
                break record;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "background work {work_id} did not reach a terminal state"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        match &record.state {
            kiana_session::subagent::WorkState::Terminal { result, .. } => {
                assert_eq!(result.terminal.status(), "success");
            }
            other => panic!("expected terminal work state, got {other:?}"),
        }

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn task_without_acceptance_criteria_is_rejected() {
    run(async {
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".to_string()]),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({"description": "no criteria", "prompt": "do work"}),
            ),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let result = get_tool_result(&harness, "task");
        assert!(result.is_error);
        assert!(
            tool_result_text(&harness, "task").contains("acceptance_criteria"),
            "{}",
            tool_result_text(&harness, "task")
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn unverifiable_acceptance_fails_the_delegated_work() {
    run(async {
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".to_string()]),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description": "missing artifact",
                    "prompt": "report done",
                    "acceptance_criteria": ["file:does-not-exist.txt exists"],
                }),
            ),
            text_message("child claims success"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let result = get_tool_result(&harness, "task");
        assert!(
            result.is_error,
            "Unverified acceptance must fail under RequirePassed: {result:?}"
        );
        let text = tool_result_text(&harness, "task");
        assert!(text.contains("task failed"), "{text}");
        let details = result.details.expect("details");
        assert_eq!(details["acceptance"]["policy"], "require_passed");
        harness.cleanup();
    })
    .await;
}

/// P1：有 active Work 时，`task` 委派追加为该 Work 的 Run，WorkId 保持稳定。
#[tokio::test]
async fn delegation_appends_a_run_to_the_active_work() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(
                ["task", "read", "bash", "edit", "write"]
                    .into_iter()
                    .map(ToString::to_string)
                    .collect(),
            ),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .create_work(
                "ship the release",
                vec!["file:acceptance.txt exists".to_string()],
            )
            .await
            .expect("create work");
        assert_eq!(work.work_id.0, 1);
        harness.session.set_active_work(Some(work.work_id));

        std::fs::write(harness.temp_dir.path().join("acceptance.txt"), "ok")
            .expect("acceptance fixture");
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description": "inspect fixture",
                    "prompt": "Report the fixture state in one line.",
                    "subagent_type": "general-purpose",
                    "acceptance_criteria": ["file:acceptance.txt exists"],
                }),
            ),
            text_message("child result"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let result = get_tool_result(&harness, "task");
        assert!(!result.is_error, "{result:?}");
        let details = result.details.expect("task details");
        assert_eq!(
            details["workId"].as_i64(),
            Some(1),
            "delegation must reuse the active WorkId: {details:?}"
        );

        let store = harness.session.durable_work_store().expect("work store");
        let header = store
            .load_work(&harness.session.session_id(), work.work_id)
            .await
            .expect("load work")
            .expect("header");
        assert_eq!(header.work_id, work.work_id, "WorkId stays stable");
        assert_eq!(header.work_uid, work.work_uid, "workUid stays stable");
        assert_eq!(header.runs.len(), 1, "the delegation appended one run");
        assert_eq!(
            header.state,
            kiana_session::subagent::work_store::WorkLifecycle::Submitted
        );
        harness.cleanup();
    })
    .await;
}
