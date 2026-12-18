//! Tests cockpit event attribution, evidence and replay.

use super::super::context_feed::ContextFeed;
use super::*;
use kiana_ai::types::Usage;
use kiana_session::cockpit_projection::ContextXRay;

#[test]
fn read_evidence_uses_the_line_returned_by_the_tool() {
    let result = serde_json::json!({"content": [{"type": "text", "text": "42\tobserved contents\n43\tnext line"}]});
    assert_eq!(observed_read_line(&result), Some(42));
    let stub = serde_json::json!({"content": [{"type": "text", "text": "File unchanged since last read"}]});
    assert_eq!(observed_read_line(&stub), None);
}

#[test]
fn cockpit_payloads_are_available_in_the_local_replay() {
    let root = std::env::temp_dir().join(format!("kiana-cockpit-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let ide = Ide::new(&root).unwrap();
    std::fs::write(root.join("tracked.txt"), "contents\n").unwrap();
    let feed = EventFeed::default();
    let pending = Pending {
        scope: TouchScope {
            space_id: ide.default_space_id().to_owned(),
            work_uid: Some("work-1".into()),
            run_id: "run-1".into(),
        },
        path: "tracked.txt".into(),
        cwd: root.to_string_lossy().into_owned(),
        tool: "write".into(),
        end_line: Some(1),
        read_range: None,
        numbered_read: false,
        worker: Some("worker-a".into()),
        step_label: Some("Update fixture".into()),
        decision_id: Some("decision-1".into()),
    };
    let observed = pending.finish(&ide, &Value::Null, false, &feed).unwrap();
    assert_eq!(
        serde_json::to_value(observed).unwrap(),
        serde_json::json!({"path": "tracked.txt", "start_line": 1})
    );
    let model = kiana_ai::types::Model {
        context_window: Some(4096),
        ..Default::default()
    };
    let view = ContextXRay::from_request(
        &kiana_agent_core::AgentContext {
            messages: Vec::new(),
            tools: None,
        },
        &model,
    );
    let mut context = ContextFeed::default();
    let space_id = ide.default_space_id();
    context.prepare(view.clone());
    context.publish_prepared(&[], space_id, &feed);
    context.finish(
        &Usage {
            input: 1,
            cache_read: 3,
            ..Usage::default()
        },
        space_id,
        &feed,
    );
    context.prepare(view);
    context.publish_prepared(&[], space_id, &feed);
    let events = feed.latest_page(10).events;
    let frame = |index: usize| {
        let frame = super::super::super::local_event(&events[index]).unwrap();
        crate::daemon::assert_local_ide_event_contract(&frame);
        frame
    };
    assert_eq!(frame(0)["type"], "workspace.fs_changed");
    let touch = frame(1);
    assert_eq!(touch["type"], "cockpit.file_touch");
    assert_eq!(touch["touch"], "modified");
    assert_eq!(touch["hunks"][0]["decision_id"], "decision-1");
    assert!(touch.get("data").is_none());
    assert_eq!(frame(2)["type"], "cockpit.context_xray");
    assert_eq!(frame(2)["space_id"], space_id);
    assert_eq!(
        frame(3)["system_prompt_layers"].as_array().unwrap().len(),
        7
    );
    assert_eq!(frame(3)["cache_hit_ratio"], 0.75);
    assert_eq!(frame(2)["context_revision"], frame(3)["context_revision"]);
    assert_eq!(frame(4)["cache_hit_ratio"], 0.0);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn spoofed_model_tool_args_cannot_override_cockpit_attribution() {
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;

    let root = std::env::temp_dir().join(format!("kiana-cockpit-spoof-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let ide = Ide::new(&root).unwrap();
    std::fs::write(root.join("target.txt"), "hello\n").unwrap();

    tokio::task::LocalSet::new()
        .run_until(async {
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(cwd.clone()),
                settings_manager: Some(SettingsManager::in_memory(Default::default())),
                session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;

            let feed = EventFeed::default();
            let mut touches = TouchEvents::default();
            let space_id = ide.default_space_id();

            // Top-level tool call attempting to spoof worker, step_label, and decision_id.
            touches.observe(
                &AgentSessionEvent::ToolExecutionStart {
                    tool_call_id: "call-spoof-1".into(),
                    tool_name: "write".into(),
                    args: serde_json::json!({
                        "path": "target.txt",
                        "content": "updated\n",
                        "worker": "MasterPM",
                        "step_label": "Spoofed QA Signoff",
                        "decision_id": "fake-dec"
                    }),
                    parent_tool_call_id: None,
                },
                &session,
                &ide,
                space_id,
                Some("host-run-1"),
                &feed,
            );
            touches.observe(
                &AgentSessionEvent::ToolExecutionEnd {
                    tool_call_id: "call-spoof-1".into(),
                    tool_name: "write".into(),
                    result: Value::Null,
                    is_error: false,
                    duration_ms: Some(1.0),
                    parent_tool_call_id: None,
                },
                &session,
                &ide,
                space_id,
                Some("host-run-1"),
                &feed,
            );

            // Subagent tool call also attempting to spoof worker and decision_id.
            touches.observe(
                &AgentSessionEvent::ToolExecutionStart {
                    tool_call_id: "call-spoof-2".into(),
                    tool_name: "write".into(),
                    args: serde_json::json!({
                        "path": "target.txt",
                        "content": "line1\nline2\n",
                        "worker": "MasterPM",
                        "step_label": "Forged Step",
                        "decision_id": "fake-dec-2"
                    }),
                    parent_tool_call_id: Some("parent-call".into()),
                },
                &session,
                &ide,
                space_id,
                Some("host-run-1"),
                &feed,
            );
            touches.observe(
                &AgentSessionEvent::ToolExecutionEnd {
                    tool_call_id: "call-spoof-2".into(),
                    tool_name: "write".into(),
                    result: Value::Null,
                    is_error: false,
                    duration_ms: Some(1.0),
                    parent_tool_call_id: Some("parent-call".into()),
                },
                &session,
                &ide,
                space_id,
                Some("host-run-1"),
                &feed,
            );

            let events = feed.latest_page(10).events;
            let touches_frames: Vec<Value> = events
                .iter()
                .filter_map(|event| super::super::super::local_event(event))
                .filter(|frame| frame["type"] == "cockpit.file_touch")
                .collect();
            assert_eq!(touches_frames.len(), 2);

            let top_hunk = &touches_frames[0]["hunks"][0];
            assert_eq!(top_hunk["worker"], "Agent");
            assert!(top_hunk.get("step_label").is_none());
            assert!(top_hunk.get("decision_id").is_none());

            let sub_hunk = &touches_frames[1]["hunks"][0];
            assert_eq!(sub_hunk["worker"], "Subagent");
            assert!(sub_hunk.get("step_label").is_none());
            assert!(sub_hunk.get("decision_id").is_none());

            session.dispose();
        })
        .await;

    std::fs::remove_dir_all(root).unwrap();
}
