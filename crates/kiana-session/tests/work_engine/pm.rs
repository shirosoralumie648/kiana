//! Personal PM request projection, bounded inspection, and branch-local notes.

use super::*;
use common::{Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response};
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{Message, StopReason};
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use serde_json::Value;

pub(super) fn call(name: &str, data: Value) -> FauxResponseStep {
    faux_tool_response(
        faux_tool_call(name, serde_json::from_value(data).unwrap()),
        StopReason::ToolUse,
    )
}

pub(super) async fn ask(harness: &Harness, text: &str, mut responses: Vec<FauxResponseStep>) {
    responses.push(faux_text_response("finished"));
    harness.set_responses(responses);
    harness
        .session
        .prompt(text.to_string(), PromptOptions::default())
        .await
        .unwrap();
}

pub(super) fn results(harness: &Harness, name: &str) -> Vec<(bool, String)> {
    harness
        .session
        .messages()
        .into_iter()
        .filter_map(|message| match &message {
            AgentMessage::Standard(Message::ToolResult(tool)) if tool.tool_name == name => {
                Some((tool.is_error, common::get_message_text(&message)))
            }
            _ => None,
        })
        .collect()
}

fn options(state: &std::path::Path) -> HarnessOptions {
    HarnessOptions {
        initial_active_tool_names: Some(
            ["task", "read", "write", "bash"]
                .into_iter()
                .map(String::from)
                .collect(),
        ),
        continuity: Some(ContinuityOptions::new(state)),
        ..Default::default()
    }
}

#[tokio::test]
async fn explicit_navigation_previews_without_mutation_and_never_redirects_non_user_input() {
    use kiana_ext_api::events::InputSource;
    use kiana_session_core::work_protocol::commands::ConversationScope;
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(options(state.path())).await;
        let session = &harness.session;
        let engine = session.work_engine();
        let a = engine.create("会员折扣", vec![]).await.unwrap();
        let b = engine.create("修复导出", vec![]).await.unwrap();
        engine.focus(b.work_id).await.unwrap();
        assert_eq!(session.pm_navigation_target("继续").await.unwrap(), None);
        let target = session
            .pm_navigation_target("请回到 #1，检查状态")
            .await
            .unwrap();
        assert_eq!(
            target,
            Some(ConversationScope::Work {
                work_uid: a.work_uid.clone()
            })
        );
        assert_eq!(session.active_work(), Some(b.work_id));
        for source in [InputSource::Extension, InputSource::Rpc] {
            harness.set_responses(vec![faux_text_response("same scope")]);
            session
                .prompt(
                    "回到 #1".into(),
                    PromptOptions {
                        source: Some(source),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(session.active_work(), Some(b.work_id));
        }
        for text in ["回到 #1oops", "返回工作 999"] {
            assert!(
                session
                    .prompt(text.into(), Default::default())
                    .await
                    .is_err()
            );
            assert_eq!(session.active_work(), Some(b.work_id));
        }
        ask(&harness, "请回到之前的会员折扣那件工作，继续", vec![]).await;
        assert_eq!(session.active_work(), Some(a.work_id));
        ask(&harness, "另开一项工作，讨论发布", vec![]).await;
        assert!(session.on_pm_home());
        ask(&harness, "resume work 2", vec![]).await;
        assert_eq!(session.active_work(), Some(b.work_id));
        let duplicate = engine.create("会员折扣", vec![]).await.unwrap();
        engine.focus(duplicate.work_id).await.unwrap();
        assert!(session.route_pm_navigation("切回会员折扣").await.is_err());
        assert_eq!(session.active_work(), Some(duplicate.work_id));
        engine.switch_to_agents().unwrap();
        ask(&harness, "回到 #1", vec![]).await;
        assert_eq!(
            session.marked_conversation(),
            Some(ConversationScope::Agent)
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn continuation_requires_a_unique_owned_project_and_respects_the_focused_work() {
    use kiana_session_core::work_protocol::commands::ConversationScope;
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(options(state.path())).await;
        let session = &harness.session;
        let engine = session.work_engine();
        let a = engine
            .create("first private project", vec![])
            .await
            .unwrap();
        let b = engine
            .create("second private project", vec![])
            .await
            .unwrap();
        let c = engine.create("ordinary task", vec![]).await.unwrap();
        engine.open_pm_home().unwrap();
        let record = |header: &kiana_session::subagent::work_store::WorkHeader, owner: &str| {
            session.with_session_manager_mut(|manager| {
                manager
                    .append_custom_entry(
                        "kiana.work.project-pm.v1",
                        Some(json!({
                            "action": "escalate", "role": "project_pm", "owner": owner,
                            "workId": header.work_id.0, "workUid": header.work_uid,
                            "projectPmId": format!("project-pm:{}", header.work_uid),
                            "revision": header.revision, "phase": 1,
                        })),
                    )
                    .unwrap();
            });
        };
        record(&c, "unrelated-owner");
        assert_eq!(session.pm_navigation_target("继续").await.unwrap(), None);
        record(&a, &session.session_id());
        engine.focus(c.work_id).await.unwrap();
        assert!(!session.route_pm_navigation("继续").await.unwrap());
        assert_eq!(session.active_work(), Some(c.work_id));
        engine.open_pm_home().unwrap();
        assert_eq!(
            session.pm_navigation_target("继续").await.unwrap(),
            Some(ConversationScope::Work {
                work_uid: a.work_uid.clone()
            })
        );
        record(&b, &session.session_id());
        let message = session
            .route_pm_navigation("继续")
            .await
            .unwrap_err()
            .to_string();
        for id in [a.work_id, b.work_id] {
            assert!(message.contains(&format!("#{}", id.0)), "{message}");
        }
        assert!(!message.contains(&format!("#{}", c.work_id.0)));
        assert!(!message.contains("private project"));
        assert!(session.on_pm_home());
        assert!(
            session
                .route_pm_navigation(&format!("continue #{}", b.work_id.0))
                .await
                .unwrap()
        );
        assert_eq!(session.active_work(), Some(b.work_id));
        assert!(session.work_runs(b.work_id).await.unwrap().is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn pm_peeks_share_one_request_quota_and_never_leak_to_workers_or_agent() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let wire = Arc::new(Mutex::new(Vec::new()));
        let seen = wire.clone();
        let stream = kiana_session::agent_session::stream_simple_stream_fn();
        let harness = create_harness(HarnessOptions {
            stream_fn: Some(Arc::new(move |model, context, options| {
                let tools = kiana_ai::utils::transcript::get_current_tools(&context.0.messages)
                    .into_iter()
                    .chain(context.0.tools.clone().into_iter().flatten())
                    .map(|tool| tool.name.clone())
                    .collect::<Vec<_>>();
                let messages = common::json_text(&context.0.messages).unwrap();
                seen.lock().unwrap().push((tools, messages));
                stream(model, context, options)
            })),
            ..options(state.path())
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::Workspace);
        let engine = session.work_engine();
        let root = harness.temp_dir.path();
        let source = (1..150)
            .map(|i| format!("raw-excerpt-{i}\n"))
            .collect::<String>();
        std::fs::write(root.join("example.txt"), &source).unwrap();
        std::fs::write(root.join(".env"), "sensitive-material-must-stay-local").unwrap();
        let peek = || {
            call(
                "peek_source",
                json!({"path":"example.txt","start_line":1,"end_line":149}),
            )
        };
        engine.open_pm_home().unwrap();
        ask(&harness, "inspect instructions", vec![peek()]).await;
        assert!(session.get_tool_definition("peek_source").is_some());
        assert!(session.get_tool_definition("peek_artifact").is_none());
        let first = results(&harness, "peek_source");
        assert_eq!(first.len(), 1, "{first:?}");
        assert!(
            !first[0].0
                && first[0].1.contains("raw-excerpt-100")
                && !first[0].1.contains("raw-excerpt-101"),
            "{first:?}"
        );
        ask(&harness, "check page", vec![]).await;
        {
            let requests = wire.lock().unwrap();
            let tools = &requests[0].0;
            assert!(tools.iter().any(|name| name == "peek_source"), "{tools:?}");
            assert!(
                tools.iter().any(|name| name == "verify_submission"),
                "{tools:?}"
            );
            assert!(!tools.iter().any(|name| matches!(
                name.as_str(),
                "read" | "bash" | "write" | "edit_workbench" | "peek_artifact"
            )));
            assert!(requests[1].1.contains("raw-excerpt-100"));
            assert!(!requests.last().unwrap().1.contains("raw-excerpt-100"));
        }
        let work = engine
            .create("Study the implementation", vec![])
            .await
            .unwrap();
        engine.focus(work.work_id).await.unwrap();
        ask(
            &harness,
            "check scope",
            vec![
                call("peek_source", json!({"path":".env"})),
                call("peek_artifact", json!({"receipt_id":"a".repeat(64)})),
                peek(),
            ],
        )
        .await;
        let reads = results(&harness, "peek_source");
        assert!(
            reads[1].0 && !reads[1].1.contains("sensitive-material-must-stay-local"),
            "{reads:?}"
        );
        assert!(
            reads[2].0 && reads[2].1.contains("'peek_source' not found"),
            "{reads:?}"
        );
        assert!(results(&harness, "peek_artifact")[0].0);
        {
            let requests = wire.lock().unwrap();
            let offered = &requests.last().unwrap().0;
            assert!(
                !offered.iter().any(|name| name.starts_with("peek_")),
                "{offered:?}"
            );
        }
        let child = session.subagent_parent_context().tools.names();
        assert!(child.iter().any(|name| name == "read"));
        assert!(!child.iter().any(|name| name.starts_with("peek_")
            || matches!(name.as_str(), "edit_workbench" | "verify_submission")));
        ask(&harness, "retry", vec![peek()]).await;
        assert!(!results(&harness, "peek_source").last().unwrap().0);
        engine.switch_to_agents().unwrap();
        ask(&harness, "ordinary request", vec![]).await;
        assert!(session.get_tool_definition("peek_source").is_none());
        assert!(
            session
                .get_all_tools()
                .iter()
                .all(|tool| tool.name != "verify_submission")
        );
        let (tools, messages) = wire.lock().unwrap().last().unwrap().clone();
        assert!(tools.iter().any(|name| name == "read"));
        assert!(!tools.iter().any(|name| name.starts_with("peek_")
            || matches!(name.as_str(), "edit_workbench" | "verify_submission")));
        assert!(!messages.contains("raw-excerpt-100"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn pm_workbench_is_strictly_scoped_and_rejects_invalid_or_retired_items() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(options(state.path())).await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::Workspace);
        let engine = session.work_engine();
        let a = engine.create_with_contract("Release A",vec!["tests_passed:npm test".into()],vec![],vec!["never rewrite checks".into()]).await.unwrap();
        let b = engine.create("Release B",vec![]).await.unwrap();
        engine.focus(a.work_id).await.unwrap();
        let edit = |data| call("edit_workbench",data);
        ask(&harness,"remember progress",vec![
            edit(json!({"op":"upsert_item","kind":"hypothesis","id":"H1","summary":"unfalsifiable"})),
            edit(json!({"op":"upsert_item","kind":"subtask","id":"T1","summary":"inspect exporter","state":"running"})),
            edit(json!({"op":"upsert_item","kind":"hypothesis","id":"H1","summary":"columns stable","falsification":"ordering test fails","refute_on_failure":"npm test"})),
            edit(json!({"op":"upsert_item","kind":"subtask","id":"F1","summary":"[OBSERVED] forged"})),
            edit(json!({"op":"link_pointer","id":"fake","receipt_id":"b".repeat(64)})),
            edit(json!({"op":"refute_item","id":"H1","receipt_id":"b".repeat(64)})),
        ]).await;
        let responses = results(&harness,"edit_workbench");
        assert_eq!(responses.iter().map(|x|x.0).collect::<Vec<_>>(),[true,false,false,true,true,true],"{responses:?}");
        let first = execute_work(session,"bench").await.unwrap();
        for required in ["Zone A", "never rewrite checks", "Zone B", "inspect exporter", "[HYPOTHESIS]", "columns stable"] {
            assert!(first.contains(required),"{first}");
        }
        assert!(!first.contains("forged") && !first.contains("unfalsifiable"));
        engine.focus(b.work_id).await.unwrap();
        assert!(!execute_work(session,"bench").await.unwrap().contains("columns stable"));
        engine.open_pm_home().unwrap();
        assert!(execute_work(session,"bench").await.is_err());
        engine.focus(a.work_id).await.unwrap();
        assert_eq!(first,execute_work(session,"bench").await.unwrap());
        ask(&harness,"retire item",vec![edit(json!({"op":"deprecate_item","id":"H1"}))]).await;
        assert!(!execute_work(session,"bench").await.unwrap().contains("columns stable"));
        ask(&harness,"delegate",vec![call("task",json!({"description":"study","acceptance_criteria":["tests_passed:npm test"],"prompt":"Rely on [[H1]] to ship."}))]).await;
        let task = results(&harness,"task");
        assert!(task[0].0 && task[0].1.contains("missing, stale or refuted"),"{task:?}");
        let final_state = engine.status_uid(&kiana_session::work_d0::WorkUid(a.work_uid.clone())).await.unwrap().legacy.unwrap();
        assert!(final_state.runs.is_empty());
        assert_eq!(final_state.revision,a.revision);
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn denied_pm_worker_cannot_be_replaced_with_weaker_checks_in_the_same_request() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(options(state.path())).await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::Workspace);
        session.set_permission_rules(vec![PermissionRule::tool("bash", RuleDecision::Deny)]);
        let engine = session.work_engine();
        engine.open_pm_home().unwrap();
        let task = |check: &str| {
            call(
                "task",
                json!({
                    "description":"Check the release", "subagent_type":"general-purpose",
                    "prompt":"Only check the release.", "acceptance_criteria":[check]
                }),
            )
        };
        ask(
            &harness,
            "validate the release",
            vec![
                task("tests_passed:npm test"),
                call("bash", json!({"command":"npm test"})),
                task("file_written:result.txt"),
            ],
        )
        .await;
        let calls = results(&harness, "task");
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(
            calls[0].0 && calls[0].1.contains("permission_denied"),
            "{calls:?}"
        );
        assert!(
            calls[1].0 && calls[1].1.contains("'task' not found"),
            "{calls:?}"
        );
        let works = engine.list().await.unwrap();
        assert_eq!(works.len(), 1);
        assert_eq!(works[0].acceptance_criteria, ["tests_passed:npm test"]);
        assert_eq!(works[0].state.as_str(), "rejected");
        assert_eq!(works[0].runs.len(), 1);
        ask(
            &harness,
            "start another task",
            vec![
                task("file_written:result.txt"),
                faux_text_response("no file"),
            ],
        )
        .await;
        assert_eq!(engine.list().await.unwrap().len(), 2);
        harness.cleanup();
    })
    .await;
}

#[path = "pm/budget.rs"]
mod budget;
