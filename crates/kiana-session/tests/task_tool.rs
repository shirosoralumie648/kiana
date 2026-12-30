//! W-01：模型可见 `task` 工具垂直切片（ADR-007）。

use crate::common;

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
use kiana_session::subagent::task_tool::task_parameters_schema;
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
async fn task_without_acceptance_criteria_succeeds_as_unverified_for_non_pm() {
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
        let details = result.details.expect("details");
        assert_eq!(details["status"], "success", "{details}");
        assert_eq!(details["acceptance"]["policy"], "allow_unverified");
        assert_eq!(details["acceptance"]["report"]["status"], "unverified");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn read_only_helpers_can_omit_acceptance_criteria() {
    run(async {
        for helper in ["explore", "plan", "reviewer"] {
            let harness = create_harness(HarnessOptions {
                initial_active_tool_names: Some(vec!["task".to_string()]),
                ..Default::default()
            })
            .await;
            harness.set_responses(vec![
                tool_call_message(
                    "task",
                    json!({
                        "description": format!("{helper} lookup"),
                        "prompt": "Report what you find.",
                        "subagent_type": helper,
                    }),
                ),
                text_message("helper report"),
                text_message("parent done"),
            ]);
            harness
                .session
                .prompt("delegate".to_string(), PromptOptions::default())
                .await
                .expect("prompt");
            let result = get_tool_result(&harness, "task");
            assert!(!result.is_error, "{helper}: {result:?}");
            let details = result.details.expect("details");
            assert_eq!(details["agent"], helper);
            assert_eq!(details["status"], "success", "{helper}: {details}");
            assert_eq!(details["acceptance"]["policy"], "allow_unverified");
            assert_eq!(details["acceptance"]["report"]["status"], "unverified");
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn unverifiable_acceptance_is_allowed_for_non_pm_delegation() {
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
                    "description": "subjective report",
                    "prompt": "report done",
                    "acceptance_criteria": ["The report is helpful"],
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
            !result.is_error,
            "Unverified acceptance must not fail a non-PM delegation: {result:?}"
        );
        let details = result.details.expect("details");
        assert_eq!(details["status"], "success", "{details}");
        assert_eq!(details["acceptance"]["policy"], "allow_unverified");
        assert_eq!(details["acceptance"]["report"]["status"], "unverified");
        assert_eq!(
            details["acceptance"]["report"]["leaves"][0]["checked"],
            false
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn failed_acceptance_is_rejected_for_non_pm_delegation() {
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
        assert!(result.is_error, "failed acceptance must fail: {result:?}");
        let details = result.details.expect("details");
        assert_eq!(details["status"], "failed", "{details}");
        assert_eq!(details["acceptance"]["policy"], "allow_unverified");
        assert_eq!(details["acceptance"]["report"]["status"], "failed");
        assert_eq!(
            details["acceptance"]["report"]["leaves"][0]["checked"],
            true
        );
        assert_eq!(details["acceptance"]["report"]["leaves"][0]["holds"], false);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn project_pm_still_requires_acceptance_criteria() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".to_string(), "read".to_string()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .create_work("ship release", vec!["file:fixture.txt exists".into()])
            .await
            .expect("create work");
        harness
            .session
            .work_engine()
            .focus(work.work_id)
            .await
            .unwrap();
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
        assert!(result.is_error, "{result:?}");
        assert!(
            tool_result_text(&harness, "task").contains("acceptance_criteria"),
            "{}",
            tool_result_text(&harness, "task")
        );
        let definition = harness
            .session
            .get_tool_definition("task")
            .expect("task definition");
        assert_eq!(
            definition.parameters["required"],
            json!(["description", "prompt", "acceptance_criteria"])
        );
        for field in ["work_id", "final_submission", "sub_pm"] {
            assert!(
                definition.parameters["properties"].get(field).is_some(),
                "PM schema must expose {field}"
            );
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn task_schema_hides_pm_only_fields_and_unavailable_background() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let definition = harness
            .session
            .get_tool_definition("task")
            .expect("task definition");
        let properties = &definition.parameters["properties"];
        for field in ["work_id", "final_submission", "sub_pm", "run_in_background"] {
            assert!(
                properties.get(field).is_none(),
                "ordinary Agent schema must omit {field}: {properties}"
            );
        }
        assert_eq!(
            definition.parameters["required"],
            json!(["description", "prompt"])
        );
        assert!(
            !definition
                .parameters
                .to_string()
                .contains("Project PM only")
        );
        harness.cleanup();

        let state = tempfile::tempdir().expect("state");
        let background = create_harness(HarnessOptions {
            continuity: Some(ContinuityOptions {
                background: true,
                ..work_continuity(&state.path().join("continuity"))
            }),
            ..Default::default()
        })
        .await;
        let definition = background
            .session
            .get_tool_definition("task")
            .expect("task definition");
        assert!(
            definition.parameters["properties"]
                .get("run_in_background")
                .is_some(),
            "background-capable sessions must expose run_in_background"
        );
        assert!(definition.parameters["properties"].get("work_id").is_none());
        assert_eq!(definition.parameters, task_parameters_schema());
        background.cleanup();
    })
    .await;
}

#[tokio::test]
async fn failed_child_reports_stop_reason_and_retry_advice() {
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
                    "description": "empty child",
                    "prompt": "do work",
                    "acceptance_criteria": ["file:does-not-exist.txt exists"],
                }),
            ),
            text_message(""),
            text_message(""),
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
            "an empty child answer must fail the parent tool result: {result:?}"
        );
        let text = tool_result_text(&harness, "task");
        assert!(text.contains("task failed:"), "{text}");
        assert!(text.contains("没有给出结果"), "{text}");
        assert!(text.contains("(stop reason: error)"), "{text}");
        assert!(
            text.contains("结果不完整：可以自己接着做，或者缩小范围后重新派一次。"),
            "{text}"
        );
        let details = result.details.expect("details");
        assert_eq!(details["status"], "failed", "{details}");
        assert_eq!(details["terminal"]["status"], "failed", "{details}");
        assert_eq!(details["terminal"]["stopReason"], "error", "{details}");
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

#[tokio::test]
async fn personal_pm_packages_retain_the_original_work_and_stop_at_escalation() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".into(), "read".into(), "write".into()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let engine = harness.session.work_engine();
        let work = harness
            .session
            .create_work("review the fixture", vec!["file:fixture.txt exists".into()])
            .await
            .unwrap();
        engine.focus(work.work_id).await.unwrap();
        std::fs::write(harness.temp_dir.path().join("fixture.txt"), "ready").unwrap();
        let assignment = || {
            tool_call_message(
                "task",
                json!({
                    "description":"check one module", "subagent_type":"sub-pm",
                    "sub_pm":{"worker":"explore","token_budget":100000},
                    "prompt":"Inspect the fixture and report any open risks.",
                    "acceptance_criteria":["file:fixture.txt exists"],
                }),
            )
        };
        harness.set_responses(vec![
            assignment(),
            text_message(r#"{"action":"dispatch","steps":["Inspect fixture","Report risks"]}"#),
            text_message("worker report"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".into(), PromptOptions::default())
            .await
            .unwrap();
        let result = get_tool_result(&harness, "task");
        assert!(!result.is_error, "{result:?}");
        let details = result.details.unwrap();
        assert_eq!(details["workId"], work.work_id.0);
        assert_eq!(
            details["engagement"]["recommendation"],
            "project_governance"
        );
        assert_eq!(details["engagement"]["executionPath"], "sub_pm_then_worker");
        assert!(details.get("projectPm").is_none());
        let route = harness
            .session
            .foreground_entries()
            .into_iter()
            .find_map(|entry| match entry {
                kiana_session_core::session_manager::SessionEntry::Custom(custom)
                    if custom.custom_type == "kiana.work.engagement_route" =>
                {
                    custom.data
                }
                _ => None,
            })
            .expect("PM route event");
        assert_eq!(route["event"], "planned");
        assert_eq!(route["workId"], work.work_id.0);
        assert_eq!(route["workUid"], work.work_uid);
        assert_eq!(route["requiresProjectPm"], false);
        assert_eq!(route["handoff"], "sub_pm_to_worker");
        let receipt = &details["subPm"];
        assert_eq!(receipt["workUid"], work.work_uid);
        assert_eq!(receipt["worker"], "explore");
        assert_eq!(receipt["milestones"], 2);
        assert_ne!(receipt["workerSessionId"], receipt["leadSessionId"]);
        let projection = engine.fleet_projection(None).unwrap();
        assert!(projection.sub_pm_supported);
        assert_eq!(
            projection.sub_pm_children,
            [receipt["leadSessionId"].as_str().unwrap()]
        );
        assert_eq!(
            harness.session.work_runs(work.work_id).await.unwrap().len(),
            1
        );
        harness.set_responses(vec![
            assignment(),
            text_message(r#"{"action":"escalate","reason":"API ownership needs a decision"}"#),
            text_message("waiting for decision"),
        ]);
        harness
            .session
            .prompt("check the remaining risk".into(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(
            harness.session.work_runs(work.work_id).await.unwrap().len(),
            1
        );
        assert_eq!(
            engine.fleet_projection(None).unwrap().sub_pm_children.len(),
            2
        );
        engine.open_pm_home().unwrap();
        assert!(
            engine
                .fleet_projection(None)
                .unwrap()
                .sub_pm_children
                .is_empty()
        );
        engine.switch_to_agents().unwrap();
        assert!(!engine.fleet_projection(None).unwrap().sub_pm_supported);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn sub_pm_can_return_a_scoped_team_to_the_owner_without_launching_a_worker() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".into(), "read".into()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .create_work("Plan release", vec!["file:fixture.txt exists".into()])
            .await
            .unwrap();
        harness.session.work_engine().focus(work.work_id).await.unwrap();
        let team = json!({
            "name":"Release","goal":"Prepare a release brief","lead":"Editor",
            "packages":[
                {"owner":"Editor","output":"Changes","check":"List by feature"},
                {"owner":"QA","output":"Risks","check":"Show impact"}
            ]
        });
        let decision = json!({
            "action":"escalate","category":"scope","reason":"need two deliverables","team":team
        });
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description":"package release work","subagent_type":"sub-pm",
                    "sub_pm":{"worker":"explore","token_budget":100000},
                    "prompt":"Review our release scope.",
                    "acceptance_criteria":["file:fixture.txt exists"]
                }),
            ),
            text_message(&decision.to_string()),
            text_message("Waiting for owner review"),
        ]);
        harness
            .session
            .prompt("Review planning options".into(), PromptOptions::default())
            .await
            .unwrap();
        let result = get_tool_result(&harness, "task");
        assert!(result.is_error, "{result:?}");
        let details = result.details.unwrap();
        assert_eq!(details["status"], "escalated");
        let receipt = &details["subPm"];
        assert_eq!(receipt["teamProposal"], team);
        assert_eq!(receipt["workUid"], work.work_uid);
        assert!(receipt.get("workerSessionId").is_none());
        assert!(harness.session.work_runs(work.work_id).await.unwrap().is_empty());
        let recorded = harness.session.foreground_entries().into_iter().any(|entry| {
            matches!(
                entry, kiana_session_core::session_manager::SessionEntry::Custom(ref custom)
                if custom.custom_type == "kiana.work.sub-pm.v1" && custom.data.as_ref() == Some(receipt)
            )
        });
        assert!(recorded);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn complex_pm_work_inserts_a_bounded_project_pm_before_worker() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".into(), "read".into(), "write".into()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .create_work(
                "long release migration",
                vec!["file:fixture.txt exists".into()],
            )
            .await
            .unwrap();
        harness
            .session
            .work_engine()
            .focus(work.work_id)
            .await
            .unwrap();
        std::fs::write(harness.temp_dir.path().join("fixture.txt"), "ready").unwrap();
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description":"长期发布流程",
                    "subagent_type":"explore",
                    "prompt":"执行迁移方案并汇报第一阶段",
                    "acceptance_criteria":["file:fixture.txt exists"],
                }),
            ),
            text_message(r#"{"action":"dispatch","steps":["inventory","migration"]}"#),
            text_message("worker report"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".into(), PromptOptions::default())
            .await
            .unwrap();
        let result = get_tool_result(&harness, "task");
        assert!(!result.is_error, "{result:?}");
        let details = result.details.expect("task details");
        assert_eq!(
            details["engagement"]["executionPath"],
            "project_pm_then_worker"
        );
        assert_eq!(details["projectPm"]["role"], "project_pm");
        assert_eq!(
            details["projectPm"]["projectPmId"],
            format!("project-pm:{}", work.work_uid)
        );
        assert_eq!(details["projectPm"]["phase"], 1);
        assert_eq!(details["projectPm"]["milestones"], 2);
        assert_ne!(
            details["projectPm"]["leadSessionId"],
            details["projectPm"]["workerSessionId"]
        );
        assert!(details.get("subPm").is_none());
        assert_eq!(details["projectPm"]["workerSucceeded"], true);
        assert_eq!(details["projectPm"]["verificationStatus"], "not_requested");
        assert_eq!(details["projectPm"]["runId"], details["runId"]);
        harness.session.work_engine().open_pm_home().unwrap();
        assert_eq!(
            harness.session.work_runs(work.work_id).await.unwrap().len(),
            1
        );
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description":"继续",
                    "subagent_type":"explore",
                    "prompt":"检查结果",
                    "acceptance_criteria":["file:fixture.txt exists"],
                }),
            ),
            FauxResponseStep::message_factory(|input| async move {
                let text = common::json_text(&input.context).unwrap_or_default();
                assert!(
                    text.contains("nextPhase") && text.contains("workerStatus"),
                    "{text}"
                );
                assert!(
                    !text.contains("worker report"),
                    "raw Worker message in planner"
                );
                faux_assistant_message(
                    r#"{"action":"dispatch","steps":["review","handoff"]}"#,
                    Default::default(),
                )
            }),
            text_message("worker phase two"),
            text_message("parent phase two"),
        ]);
        harness
            .session
            // The PM is on its Home. A bare continuation must resolve the
            // sole resumable Project PM Work before the model sees the turn.
            .prompt("继续".into(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(harness.session.active_work(), Some(work.work_id));
        let second = get_tool_result(&harness, "task");
        assert!(!second.is_error, "{second:?}");
        let second_details = second.details.expect("second task details");
        assert_eq!(
            second_details["engagement"]["reasons"],
            json!(["existing_work", "existing_project"])
        );
        assert_eq!(
            second_details["engagement"]["effectiveRoute"],
            "project_governance"
        );
        assert_eq!(second_details["projectPm"]["phase"], 2, "{second_details}");
        assert!(tool_result_text(&harness, "task").contains("Project PM phase 2"));
        assert_eq!(
            second_details["projectPm"]["projectPmId"],
            format!("project-pm:{}", work.work_uid)
        );
        assert_eq!(
            harness.session.work_runs(work.work_id).await.unwrap().len(),
            2
        );
        let timeline = harness
            .session
            .work_engine()
            .timeline_projection(None, 50)
            .unwrap();
        let result = timeline
            .entries
            .iter()
            .find(|item| {
                item.status.as_deref() == Some("worker_result") && item.summary.contains("phase 2")
            })
            .expect("phase 2 receipt");
        assert_eq!(
            result.identity.run_id.as_deref(),
            second_details["runId"].as_str()
        );
        assert!(result.summary.contains("acceptanceStatus=passed"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn user_project_policy_routes_a_short_work_through_project_pm() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "workEngagement": {
                    "policy": "project",
                    "projectPmBudget": 24000
                }
            }))),
            initial_active_tool_names: Some(vec!["task".into(), "read".into(), "write".into()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .create_work(
                "short fixture repair",
                vec!["file:fixture.txt exists".into()],
            )
            .await
            .unwrap();
        harness
            .session
            .work_engine()
            .focus(work.work_id)
            .await
            .unwrap();
        std::fs::write(harness.temp_dir.path().join("fixture.txt"), "ready").unwrap();
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description":"修复一个测试",
                    "subagent_type":"explore",
                    "prompt":"检查 fixture 并汇报",
                    "acceptance_criteria":["file:fixture.txt exists"],
                }),
            ),
            text_message(r#"{"action":"dispatch","steps":["inspect"]}"#),
            text_message("worker report"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate short task".into(), PromptOptions::default())
            .await
            .unwrap();
        let result = get_tool_result(&harness, "task");
        assert!(!result.is_error, "{result:?}");
        let details = result.details.expect("task details");
        assert_eq!(details["engagement"]["recommendation"], "direct_worker");
        assert_eq!(
            details["engagement"]["effectiveRoute"],
            "project_governance"
        );
        assert_eq!(details["engagement"]["policy"], "project");
        assert_eq!(details["engagement"]["projectPmBudget"], 24000);
        let timeline = harness
            .session
            .work_engine()
            .timeline_projection(None, 50)
            .unwrap();
        assert!(
            timeline.entries.iter().any(|item| item
                .summary
                .contains("project_governance (recommended direct_worker)")
                && item.summary.contains("pending_project_pm")),
            "{timeline:?}"
        );
        assert_eq!(
            details["engagement"]["executionPath"],
            "project_pm_then_worker"
        );
        assert_eq!(details["projectPm"]["workerSucceeded"], true);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn invalid_project_pm_plan_stops_before_worker_creation() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".into(), "read".into(), "write".into()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .create_work(
                "long release migration",
                vec!["file:fixture.txt exists".into()],
            )
            .await
            .unwrap();
        harness
            .session
            .work_engine()
            .focus(work.work_id)
            .await
            .unwrap();
        std::fs::write(harness.temp_dir.path().join("fixture.txt"), "ready").unwrap();
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description":"长期发布流程",
                    "subagent_type":"explore",
                    "prompt":"执行迁移方案并汇报第一阶段",
                    "acceptance_criteria":["file:fixture.txt exists"],
                }),
            ),
            text_message(r#"{"action":"dispatch","steps":[]}"#),
            text_message("planner rejected"),
        ]);
        harness
            .session
            .prompt("delegate invalid plan".into(), PromptOptions::default())
            .await
            .unwrap();
        let result = get_tool_result(&harness, "task");
        assert!(result.is_error, "{result:?}");
        let error = tool_result_text(&harness, "task");
        assert!(
            error.contains("package decision is empty or too long")
                && error.contains("No worker started"),
            "invalid Project PM output must be rejected before dispatch: {error}"
        );
        assert_eq!(
            harness.session.work_runs(work.work_id).await.unwrap().len(),
            0,
            "invalid Project PM planning must never start a Worker"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn idle_pm_delivers_a_background_verdict_once_only_in_the_originating_home() {
    run(async {
        use kiana_session_core::session_manager::SessionEntry;
        use std::time::Duration;
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".into(), "read".into()]),
            continuity: Some(ContinuityOptions {
                background: true,
                ..work_continuity(&state.path().join("continuity"))
            }),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let engine = session.work_engine();
        engine.open_pm_home().unwrap();
        let gate = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dispatch = FauxResponseStep::message_factory({
            let gate = Arc::clone(&gate);
            let calls = Arc::clone(&calls);
            move |input| {
                let gate = Arc::clone(&gate);
                let calls = Arc::clone(&calls);
                async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if common::json_text(&input.context)
                        .unwrap_or_default()
                        .contains("worker for a project PM assignment")
                    {
                        gate.notified().await;
                        faux_assistant_message("missing fixture", Default::default())
                    } else {
                        faux_assistant_message("queued", Default::default())
                    }
                }
            }
        });
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description":"review missing fixture","prompt":"Check the fixture",
                    "run_in_background":true,"final_submission":true,
                    "acceptance_criteria":["file:missing.txt exists"]
                }),
            ),
            dispatch.clone(),
            dispatch.clone(),
            dispatch,
        ]);
        tokio::time::timeout(
            Duration::from_secs(12),
            session.prompt(
                "delegate in the background".into(),
                PromptOptions::default(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let handle = get_tool_result(&harness, "task").details.unwrap();
        assert_eq!(handle["background"], true, "{handle:?}");
        let notifications = || {
            session
                .foreground_entries()
                .into_iter()
                .filter_map(|entry| match entry {
                    SessionEntry::CustomMessage(message)
                        if message.custom_type == "kiana.background-task" =>
                    {
                        Some(message)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        engine.switch_to_agents().unwrap();
        gate.notify_one();
        tokio::time::timeout(Duration::from_secs(12), async {
            while session.pending_background_notifications() == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(notifications().is_empty());
        engine.open_pm_home().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while notifications().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let messages = notifications();
        assert_eq!(messages.len(), 1);
        let details = messages[0].details.as_ref().unwrap();
        assert_eq!(details["runId"], handle["runId"]);
        assert_eq!(details["taskId"], handle["taskId"]);
        assert!(
            details["reason"]
                .as_str()
                .unwrap()
                .contains("Host verification: rejected"),
            "{details:?}"
        );
        assert_eq!(session.pending_background_notifications(), 0);
        engine.switch_to_agents().unwrap();
        assert!(notifications().is_empty());
        engine.open_pm_home().unwrap();
        assert_eq!(notifications().len(), 1);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn explore_thoroughness_and_builtin_prompts_reach_child_requests() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let user_texts = Arc::new(Mutex::new(Vec::new()));
        let system_prompts = Arc::new(Mutex::new(Vec::new()));
        let stream = kiana_session::agent_session::stream_simple_stream_fn();
        let (u_record, s_record) = (Arc::clone(&user_texts), Arc::clone(&system_prompts));
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["task".to_string(), "read".to_string()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            stream_fn: Some(Arc::new(move |model, context, options| {
                u_record
                    .lock()
                    .unwrap()
                    .push(user_texts_in_context(&context.0));
                s_record
                    .lock()
                    .unwrap()
                    .push(get_current_system_prompt(&context.0.messages));
                stream(model, context, options)
            })),
            ..Default::default()
        })
        .await;
        std::fs::write(harness.temp_dir.path().join("acceptance.txt"), "ok")
            .expect("acceptance fixture");
        harness.set_responses(vec![
            tool_call_message(
                "task",
                json!({
                    "description": "quick search",
                    "prompt": "Find where settings are loaded.",
                    "subagent_type": "explore",
                    "thoroughness": "quick",
                    "acceptance_criteria": ["file:acceptance.txt exists"],
                }),
            ),
            text_message("explore child result"),
            tool_call_message(
                "task",
                json!({
                    "description": "review changes",
                    "prompt": "Review the change.",
                    "subagent_type": "reviewer",
                    "acceptance_criteria": ["file:acceptance.txt exists"],
                }),
            ),
            text_message("review child result"),
            text_message("parent done"),
        ]);
        harness
            .session
            .prompt("delegate".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let user_texts = user_texts.lock().unwrap();
        assert!(
            user_texts.iter().flatten().any(|text| {
                text.starts_with("Thoroughness: quick\n\n")
                    && text.contains("Find where settings are loaded.")
            }),
            "explore user prompt must carry the requested thoroughness: {user_texts:?}"
        );
        let systems = system_prompts.lock().unwrap();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        for marker in [
            "You are the built-in `explore` subagent",
            "You are the built-in `reviewer` subagent",
        ] {
            let prompt = systems
                .iter()
                .find(|prompt| prompt.contains(marker))
                .unwrap_or_else(|| panic!("missing child system prompt for {marker}"));
            assert!(prompt.starts_with("<environment>\n"));
            assert!(prompt.contains(&format!(
                "Working directory: {}",
                harness.session.session_manager().get_cwd()
            )));
            assert!(prompt.contains(&format!("Current date: {today}\n")));
        }
        harness.cleanup();
    })
    .await;
}

#[test]
fn read_only_review_tools_allow_only_allowlisted_git_inspection() {
    use kiana_policy::{PermissionMode, PermissionPolicy, RuleDecision};
    use serde_json::json;

    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().canonicalize().unwrap();
    let request = |tool: &str| {
        let args = if tool == "git_diff" {
            json!({"scope": "all"})
        } else {
            json!({})
        };
        kiana_policy::PermissionRequest::from_tool_call_with(tool, &args, cwd.clone(), false)
    };
    let tools = kiana_session::subagent::ToolPermissionSet::from_ids(
        ["read", "git_status", "git_diff"]
            .into_iter()
            .map(kiana_session::subagent::CanonicalToolId::parse)
            .collect::<Vec<_>>(),
    );
    let bundled = ["git_status".to_owned(), "git_diff".to_owned()];
    let context = kiana_session::subagent::SubagentPermissionContext::new(
        None,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        cwd.clone(),
        tools.clone(),
        Vec::new(),
        kiana_session::subagent::SubagentApprovalMode::Headless,
    )
    .with_bundled_extension_tools(bundled.clone());
    // 仅凭工具来源和 HEAD 还不能确认 Git 管理目录属于当前工作区。
    let git_dir = cwd.join(".git");
    std::fs::create_dir_all(git_dir.join("refs")).unwrap();
    std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    for tool in ["git_status", "git_diff"] {
        assert!(context.evaluate(&request(tool)).is_deny(), "{tool}");
    }
    std::fs::create_dir(git_dir.join("objects")).unwrap();
    for tool in ["git_status", "git_diff"] {
        assert!(context.evaluate(&request(tool)).is_allow(), "{tool}");
    }
    for tool in ["write", "edit", "bash"] {
        assert!(context.evaluate(&request(tool)).is_deny(), "{tool}");
    }

    // 只有确认来自内置扩展工厂的同名工具才能自动放行；SDK/扩展注册的同名工具按普通
    // `Other` 工具处理，headless 只读子代理里被拒绝。
    let unverified = kiana_session::subagent::SubagentPermissionContext::new(
        None,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        cwd.clone(),
        tools.clone(),
        Vec::new(),
        kiana_session::subagent::SubagentApprovalMode::Headless,
    )
    .with_bundled_extension_tools(["unrelated_tool".to_owned()]);
    for tool in ["git_status", "git_diff"] {
        assert!(unverified.evaluate(&request(tool)).is_deny(), "{tool}");
    }

    // 不在 allowlist 或被 disallowedTools 排除时不能调用。
    let narrowed = kiana_session::subagent::SubagentPermissionContext::new(
        None,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        cwd.clone(),
        kiana_session::subagent::ToolPermissionSet::from_ids([
            kiana_session::subagent::CanonicalToolId::parse("git_diff"),
        ]),
        vec![kiana_session::subagent::ToolPattern::new("git_diff")],
        kiana_session::subagent::SubagentApprovalMode::Headless,
    )
    .with_bundled_extension_tools(bundled.clone());
    assert!(narrowed.evaluate(&request("git_diff")).is_deny());
    assert!(narrowed.evaluate(&request("git_status")).is_deny());

    // 父策略的显式 Deny / Ask 规则优先于内置 Git 审查工具的自动放行。
    let mut parent_policy = PermissionPolicy::new(PermissionMode::ReadOnly, cwd.clone());
    parent_policy
        .rules
        .push(kiana_policy::PermissionRule::Tool {
            pattern: "git_diff".to_string(),
            decision: RuleDecision::Deny,
            reason: Some("parent denies diff".to_string()),
        });
    let denied_by_parent = kiana_session::subagent::SubagentPermissionContext::new(
        Some(&parent_policy),
        PermissionMode::ReadOnly,
        Some(PermissionMode::ReadOnly),
        cwd.clone(),
        tools,
        Vec::new(),
        kiana_session::subagent::SubagentApprovalMode::Headless,
    )
    .with_bundled_extension_tools(bundled);
    assert!(denied_by_parent.evaluate(&request("git_diff")).is_deny());
    assert!(denied_by_parent.evaluate(&request("git_status")).is_allow());
}
