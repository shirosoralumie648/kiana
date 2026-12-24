use crate::common;

use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response,
    get_tool_result, run, settings_from_json,
};
use kiana_ai::types::{StopReason, ToolCall, ToolCallKind, UserContentBlock};
use kiana_session::agent_session::{AgentSessionEvent, PlanStepStatus, PromptOptions};
use kiana_session_core::session_manager::{CustomEntry, SessionEntry, SessionManager};
use serde_json::{Value, json};

const STATE: &str = "kiana.plan.state";
const TODO_SUCCESS: &str = "Todos have been modified successfully. Ensure that you continue to use the todo list to track your progress. Please proceed with the current tasks if applicable";

async fn call(harness: &Harness, name: &str, args: Value) -> (bool, String) {
    assert!(
        harness
            .session
            .get_active_tool_names()
            .contains(&name.to_string())
    );
    harness.set_responses(vec![
        faux_tool_response(
            ToolCall {
                kind_tool_call: ToolCallKind::ToolCall,
                id: format!("plan-call-{}", uuid::Uuid::new_v4()),
                name: name.to_string(),
                arguments: args.as_object().unwrap().clone().into_iter().collect(),
                thought_signature: None,
                namespace: None,
                arguments_error: None,
            },
            StopReason::ToolUse,
        ),
        faux_text_response("Done"),
    ]);
    harness
        .session
        .prompt("Update the plan".to_string(), PromptOptions::default())
        .await
        .unwrap();
    let result = get_tool_result(harness, name);
    let [UserContentBlock::Text(text)] = &result.content[..] else {
        panic!("Expected one text block, got {:?}", result.content);
    };
    (result.is_error, text.text.clone())
}

fn entries(harness: &Harness) -> Vec<CustomEntry> {
    harness
        .session_entries()
        .into_iter()
        .filter_map(|entry| match entry {
            SessionEntry::Custom(custom) if custom.custom_type == STATE => Some(custom),
            _ => None,
        })
        .collect()
}

fn steps(args: Value) -> Value {
    json!({"plan": args})
}

#[tokio::test]
async fn update_plan_persists_kiana_plan_state_entry() {
    run(async {
        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path().to_str().unwrap();
        let mut manager = SessionManager::create(dir, Some(dir), None).unwrap();
        let path = manager.get_session_file().unwrap().to_string();
        manager
            .append_custom_entry("plan-mode", Some(json!({"enabled": true})))
            .unwrap();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..HarnessOptions::default()
        })
        .await;
        let plan = json!([
            {"step":"调研", "status":"in_progress"},
            {"step":"实现", "status":"pending"}
        ]);
        assert_eq!(
            call(
                &harness,
                "update_plan",
                json!({"explanation":"phase 1", "plan":plan})
            )
            .await,
            (false, "Plan updated".to_string())
        );
        let entries = entries(&harness);
        let [entry] = &entries[..] else {
            panic!("Expected exactly one plan entry, got {entries:?}");
        };
        let state = harness.session.plan_state();
        let plan_id = state.plan_id.as_deref().unwrap();
        assert!(!plan_id.is_empty());
        let updated_at = state.updated_at.unwrap();
        assert!(updated_at > 0);
        let expected_data = json!({
            "schemaVersion":1, "planId":plan_id, "revision":1, "steps":plan,
            "planMode":"approval", "approved":false, "path":null, "content":null,
            "prePlanMode":null, "updatedAt":updated_at, "explanation":"phase 1"
        });
        assert_eq!(entry.data.as_ref().unwrap(), &expected_data);
        let line = kiana_json::stringify(&json!({
            "type":"custom", "customType":STATE, "data":kiana_json::sort_js_keys(&expected_data),
            "id":entry.id, "parentId":entry.parent_id, "timestamp":entry.timestamp
        }));
        let file = std::fs::read_to_string(&path).unwrap();
        let persisted: Vec<_> = file
            .lines()
            .filter(|line| line.contains("\"customType\":\"kiana.plan.state\""))
            .collect();
        assert_eq!(persisted, [line.as_str()]);
        let events: Vec<_> = harness
            .events_of_type("entry_appended")
            .into_iter()
            .filter_map(|event| match event {
                AgentSessionEvent::EntryAppended {
                    entry: SessionEntry::Custom(custom),
                } if custom.custom_type == STATE => Some(custom.id),
                _ => None,
            })
            .collect();
        assert_eq!(events.as_slice(), std::slice::from_ref(&entry.id));
        assert!(state.plan_mode);
        harness.cleanup();
        drop(harness);

        let resumed = create_harness(HarnessOptions {
            session_manager: Some(SessionManager::open(&path, None, None).unwrap()),
            ..HarnessOptions::default()
        })
        .await;
        assert_eq!(resumed.session.plan_state(), state);
        assert_eq!(
            call(&resumed, "update_plan", steps(json!([]))).await,
            (false, "Plan updated".into())
        );
        assert_eq!(resumed.session.plan_state().revision, 2);
        assert_eq!(resumed.session.plan_state().plan_id, state.plan_id);
        resumed.cleanup();
    })
    .await;
}

#[tokio::test]
async fn update_plan_revision_is_monotonic() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let first = steps(json!([{"step":"One", "status":"pending"}]));
        let done = steps(json!([
            {"step":"One", "status":"completed"}, {"step":"Two", "status":"completed"}
        ]));
        let mut plan_id = None;
        for (index, args) in [first, done.clone(), done].into_iter().enumerate() {
            assert_eq!(
                call(&harness, "update_plan", args).await,
                (false, "Plan updated".into())
            );
            let state = harness.session.plan_state();
            if index == 0 {
                plan_id = state.plan_id.clone();
            } else {
                assert_eq!(state.steps.len(), 2);
                assert!(
                    state
                        .steps
                        .iter()
                        .all(|step| step.status == PlanStepStatus::Completed)
                );
            }
            assert_eq!(state.revision, index as u64 + 1);
            assert_eq!(state.plan_id, plan_id);
        }
        let entries = entries(&harness);
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[1].data.as_ref().unwrap()["steps"],
            entries[2].data.as_ref().unwrap()["steps"]
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn todo_write_alias_maps_to_plan_steps_and_clears_when_all_done() {
    run(async {
        let harness = todo_harness().await;
        let todo = |content: &str, status: &str, active_form: &str| {
            json!({"content":content, "status":status, "activeForm":active_form})
        };
        let a = todo("A", "completed", "Doing A");
        let b = todo("B", "in_progress", "Doing B");
        for (index, todos) in [
            json!([a, b]),
            json!([a, todo("B", "completed", "Doing B")]),
            json!([b]),
            json!([]),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(call(&harness, "TodoWrite", json!({"todos":todos})).await, (false, TODO_SUCCESS.into()));
            let state = harness.session.plan_state();
            assert_eq!(state.revision, index as u64 + 1);
            assert_eq!(state.steps.len(), [2, 0, 1, 0][index]);
        }
        let entries = entries(&harness);
        assert_eq!(entries[0].data.as_ref().unwrap()["steps"], json!([
            {"step":"A", "status":"completed", "activeForm":"Doing A"},
            {"step":"B", "status":"in_progress", "activeForm":"Doing B"}
        ]));
        for index in [1, 3] {
            assert_eq!(entries[index].data.as_ref().unwrap()["steps"], json!([]));
        }
        harness.cleanup();
    })
    .await;
}

async fn todo_harness() -> Harness {
    create_harness(HarnessOptions {
        settings: Some(settings_from_json(
            json!({"planning":{"tracking":"todo_write"}}),
        )),
        ..HarnessOptions::default()
    })
    .await
}

#[tokio::test]
async fn todo_write_rejects_blocked_and_empty_fields() {
    run(async {
        let harness = todo_harness().await;
        let todos = |item| json!({"todos":[item]});
        for (args, expected) in [
            (
                todos(json!({"content":"A", "status":"blocked", "activeForm":"Doing A"})),
                "TodoWrite only supports pending, in_progress, completed",
            ),
            (
                todos(json!({"content":"", "status":"pending", "activeForm":"Doing A"})),
                "content must not be empty",
            ),
            (
                todos(json!({"content":"A", "status":"pending", "activeForm":" "})),
                "activeForm must not be empty",
            ),
            (json!({"todos":[], "owner":"A"}), "unknown field \"owner\""),
            (
                todos(
                    json!({"content":"A", "status":"pending", "activeForm":"Doing A", "owner":"A"}),
                ),
                "unknown field \"owner\"",
            ),
            (
                todos(json!({"content":3, "status":"pending", "activeForm":"Doing A"})),
                "content must be a string",
            ),
        ] {
            assert_eq!(
                call(&harness, "TodoWrite", args).await,
                (true, expected.into())
            );
            assert!(entries(&harness).is_empty());
        }
        assert_eq!(
            call(&harness, "TodoWrite", json!({"todos":[]})).await,
            (false, TODO_SUCCESS.into())
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn update_plan_rejects_invalid_input_without_writing() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let completed = steps(json!([{"step":"Done", "status":"completed"}]));
        assert!(!call(&harness, "update_plan", completed.clone()).await.0);
        for (args, error) in [
            (steps(json!([{"step":"A", "status":"in_progress"}, {"step":"B", "status":"in_progress"}])), Some("at most 1 step may be in_progress")),
            (steps(json!([{"step":"A", "status":"doing"}])), Some("unknown status \"doing\"; expected pending, in_progress, completed, blocked")),
            (steps(json!([{"step":" \t", "status":"pending"}])), Some("step must not be empty")),
            (json!({"plan":[], "owner":"user"}), Some("unknown field \"owner\"")),
            (steps(json!("[]")), Some("plan must be an array")),
            (steps(json!([{"step":"Done", "status":"pending"}])), Some("completed steps cannot be reverted when requireReconcile is true")),
            (steps(json!([])), None),
        ] {
            let count = entries(&harness).len();
            let before = harness.session.plan_state();
            let result = call(&harness, "update_plan", args).await;
            if let Some(error) = error {
                assert_eq!(result, (true, error.into()));
                assert_eq!(entries(&harness).len(), count);
                assert_eq!(harness.session.plan_state(), before);
                assert!(!call(&harness, "update_plan", completed.clone()).await.0);
            } else {
                assert_eq!(result, (false, "Plan updated".into()));
                assert_eq!(entries(&harness).len(), count + 1);
                assert!(harness.session.plan_state().steps.is_empty());
            }
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn update_plan_applies_nondefault_reconcile_and_progress_limits() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(
                json!({"planning":{"requireReconcile":false, "maxInProgress":2}}),
            )),
            ..HarnessOptions::default()
        })
        .await;
        assert!(
            !call(
                &harness,
                "update_plan",
                steps(json!([{"step":"A", "status":"completed"}]))
            )
            .await
            .0
        );
        let next = json!([
            {"step":"A", "status":"in_progress"}, {"step":"B", "status":"in_progress"},
            {"step":"C", "status":"blocked"}
        ]);
        assert!(!call(&harness, "update_plan", steps(next)).await.0);
        assert_eq!(
            harness.session.plan_state().steps[2].status,
            PlanStepStatus::Blocked
        );
        let excess = steps(json!([
            {"step":"A", "status":"in_progress"}, {"step":"B", "status":"in_progress"},
            {"step":"C", "status":"in_progress"}
        ]));
        assert_eq!(
            call(&harness, "update_plan", excess).await,
            (true, "at most 2 steps may be in_progress".into())
        );
        assert_eq!(entries(&harness).len(), 2);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn planning_tracking_selects_only_the_configured_tool() {
    run(async {
        for (tracking, excluded, expected) in [
            ("update_plan", None, Some("update_plan")),
            ("todo_write", None, Some("TodoWrite")),
            ("off", None, None),
            ("task_tools", None, None),
            ("update_plan", Some("update_plan"), None),
        ] {
            let harness = create_harness(HarnessOptions {
                settings: Some(settings_from_json(
                    json!({"planning":{"tracking":tracking}}),
                )),
                excluded_tool_names: excluded.map(|name| vec![name.to_string()]),
                ..HarnessOptions::default()
            })
            .await;
            let active = harness.session.get_active_tool_names();
            for name in ["update_plan", "TodoWrite"] {
                assert_eq!(
                    active.iter().any(|active| active == name),
                    Some(name) == expected
                );
                assert_eq!(
                    harness.session.get_tool_definition(name).is_some(),
                    Some(name) == expected
                );
            }
            harness.cleanup();
        }
    })
    .await;
}
