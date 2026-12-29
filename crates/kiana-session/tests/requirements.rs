//! Issue #335：要求清单的折叠、压缩保留、来源区分、更正与 `/requirements` 命令。

use crate::common;

use std::sync::{Arc, Mutex};

use common::*;
use kiana_agent_core::types::{AgentEvent, AgentMessage, QueueMode};
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_ai::types::{
    Context, Message, SystemContent, SystemMessage, SystemRole, TextContent, TextKind, UserContent,
    UserContentBlock, UserMessage, UserRole,
};
use kiana_ext_api::events::InputSource;
use kiana_session::agent_session::{PendingMessageKind, PromptOptions};
use kiana_session::requirements::{
    REQUIREMENT_ENTRY, REQUIREMENTS_COMMAND_USAGE, RequirementList, RequirementSource,
    apply_overlays, execute_command, format_json, format_text,
};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};

fn manager() -> SessionManager {
    SessionManager::in_memory(env!("CARGO_MANIFEST_DIR"), None, None).expect("in-memory session")
}

fn requirement_data(text: &str, source: &str, corrects: Option<&str>) -> Value {
    let mut data = json!({"schemaVersion": 1, "source": source, "text": text});
    if let Some(id) = corrects {
        data["corrects"] = json!(id);
    }
    data
}

fn append_requirement(
    manager: &mut SessionManager,
    text: &str,
    source: &str,
    corrects: Option<&str>,
) -> String {
    manager
        .append_custom_entry(
            REQUIREMENT_ENTRY,
            Some(requirement_data(text, source, corrects)),
        )
        .expect("append requirement")
}

fn user_message(text: &str, timestamp: i64) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Blocks(vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.to_string(),
            text_signature: None,
        })]),
        timestamp,
    }))
}

fn system_message(text: &str) -> AgentMessage {
    AgentMessage::Standard(Message::System(SystemMessage {
        role: SystemRole::System,
        content: SystemContent::Text(text.to_string()),
        sections: None,
        tools_added: None,
        tools_removed: None,
        timestamp: 0,
    }))
}

fn overlay_texts(messages: &[Message]) -> Vec<String> {
    user_texts_in_context(&Context {
        system_prompt: None,
        messages: messages.to_vec(),
        tools: None,
    })
    .into_iter()
    .filter(|text| text.trim_start().starts_with("<kiana-requirements"))
    .collect()
}

fn standard_messages(messages: &[AgentMessage]) -> Vec<Message> {
    messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(message) => Some(message.clone()),
            AgentMessage::Custom(_) => None,
        })
        .collect()
}

#[test]
fn source_from_input_source_maps_extension_to_system() {
    assert_eq!(
        RequirementSource::from_input_source(None),
        RequirementSource::User
    );
    assert_eq!(
        RequirementSource::from_input_source(Some(InputSource::Interactive)),
        RequirementSource::User
    );
    assert_eq!(
        RequirementSource::from_input_source(Some(InputSource::Rpc)),
        RequirementSource::User
    );
    assert_eq!(
        RequirementSource::from_input_source(Some(InputSource::Extension)),
        RequirementSource::System
    );
}

#[test]
fn fold_ignores_other_custom_types_and_malformed_entries() {
    let mut manager = manager();
    manager
        .append_custom_entry(
            "kiana.other",
            Some(requirement_data("ignored", "user", None)),
        )
        .expect("other custom");
    append_requirement(&mut manager, "keep me", "user", None);
    manager
        .append_custom_entry(
            REQUIREMENT_ENTRY,
            Some(json!({"schemaVersion": 2, "source": "user", "text": "future"})),
        )
        .expect("future schema");
    manager
        .append_custom_entry(
            REQUIREMENT_ENTRY,
            Some(json!({"schemaVersion": 1, "source": "user", "text": "   "})),
        )
        .expect("empty text");
    manager
        .append_custom_entry(
            REQUIREMENT_ENTRY,
            Some(json!({"schemaVersion": 1, "source": "robot", "text": "bad source"})),
        )
        .expect("bad source");
    manager
        .append_custom_entry(REQUIREMENT_ENTRY, None)
        .expect("missing data");

    let branch = manager.get_branch(None);
    let list = RequirementList::fold(&branch);
    assert_eq!(list.entries().len(), 1);
    assert_eq!(list.entries()[0].text, "keep me");
}

#[test]
fn fold_keeps_old_and_new_entries_and_activates_latest_in_chain() {
    let mut manager = manager();
    let first = append_requirement(&mut manager, "use tabs", "user", None);
    let second = append_requirement(&mut manager, "use spaces", "user", Some(&first));
    let third = append_requirement(&mut manager, "use four spaces", "user", Some(&second));

    let branch = manager.get_branch(None);
    let list = RequirementList::fold(&branch);
    assert_eq!(list.entries().len(), 3);
    assert_eq!(
        list.entries()[0].superseded_by.as_deref(),
        Some(second.as_str())
    );
    assert_eq!(list.entries()[1].corrects.as_deref(), Some(first.as_str()));
    assert_eq!(
        list.entries()[1].superseded_by.as_deref(),
        Some(third.as_str())
    );
    assert_eq!(list.entries()[2].corrects.as_deref(), Some(second.as_str()));
    assert!(list.entries()[2].superseded_by.is_none());
    let active = list.active_user_requirements();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, third);
    assert_eq!(active[0].text, "use four spaces");
}

#[test]
fn fold_ignores_invalid_corrections_but_keeps_new_entries() {
    let mut manager = manager();
    let user_id = append_requirement(&mut manager, "user rule", "user", None);
    let scheduled_id = append_requirement(&mut manager, "nightly task", "scheduled", None);
    let unknown = append_requirement(&mut manager, "fix missing", "user", Some("missing-id"));
    let non_user_target =
        append_requirement(&mut manager, "fix scheduled", "user", Some(&scheduled_id));
    let non_user_source =
        append_requirement(&mut manager, "scheduled fix", "scheduled", Some(&user_id));
    let corrected = append_requirement(&mut manager, "fixed rule", "user", Some(&user_id));
    let already_corrected = append_requirement(&mut manager, "second fix", "user", Some(&user_id));

    let branch = manager.get_branch(None);
    let list = RequirementList::fold(&branch);
    assert_eq!(list.entries().len(), 7);

    let get = |id: &str| list.get(id).expect("entry");
    assert_eq!(get(&unknown).corrects, None);
    assert_eq!(get(&non_user_target).corrects, None);
    assert_eq!(get(&non_user_source).corrects, None);
    assert_eq!(get(&corrected).corrects.as_deref(), Some(user_id.as_str()));
    assert_eq!(get(&already_corrected).corrects, None);
    assert_eq!(
        get(&user_id).superseded_by.as_deref(),
        Some(corrected.as_str())
    );
    assert_eq!(get(&scheduled_id).superseded_by, None);

    let active = list.active_user_requirements();
    let active_ids: Vec<&str> = active.iter().map(|entry| entry.id.as_str()).collect();
    assert!(active_ids.contains(&corrected.as_str()));
    assert!(active_ids.contains(&unknown.as_str()));
    assert!(active_ids.contains(&non_user_target.as_str()));
    assert!(active_ids.contains(&already_corrected.as_str()));
    assert!(!active_ids.contains(&user_id.as_str()));
    assert!(!active_ids.contains(&scheduled_id.as_str()));
    assert!(!active_ids.contains(&non_user_source.as_str()));
}

#[test]
fn overlays_do_nothing_without_compaction_or_correction() {
    let mut manager = manager();
    let message_id = manager
        .append_message(user_message("hello", 1))
        .expect("message");
    assert!(!message_id.is_empty());
    append_requirement(&mut manager, "keep me", "user", None);
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut messages = projection.messages.clone();
    let before = messages.clone();
    apply_overlays(&mut messages, &branch, &projection);
    assert_eq!(messages, before);
}

#[test]
fn overlay_after_compaction_keeps_first_requirement_and_is_idempotent() {
    let mut manager = manager();
    let kept_id = manager
        .append_message(user_message("first turn", 1))
        .expect("message");
    let requirement_id = append_requirement(&mut manager, "always answer in Chinese", "user", None);
    assert!(!requirement_id.is_empty());
    manager
        .append_compaction("summary", Some(&kept_id), 100.0, None, None, None)
        .expect("compaction");
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut messages = projection.messages.clone();
    apply_overlays(&mut messages, &branch, &projection);

    let overlays = overlay_texts(&standard_messages(&messages));
    assert_eq!(overlays.len(), 1, "{overlays:?}");
    assert!(overlays[0].contains("kind=\"compaction\""));
    assert!(overlays[0].contains("always answer in Chinese"));
    let summary_index = messages
        .iter()
        .position(|message| message.role() == "compactionSummary")
        .expect("compaction summary");
    let overlay_index = messages
        .iter()
        .position(|message| matches!(message, AgentMessage::Standard(Message::User(user)) if user.timestamp == 0))
        .expect("overlay");
    assert_eq!(overlay_index, summary_index + 1);
    let AgentMessage::Standard(Message::User(overlay)) = &messages[overlay_index] else {
        panic!("overlay must be a standard user message");
    };
    assert_eq!(overlay.role, UserRole::User);

    let once = messages.clone();
    apply_overlays(&mut messages, &branch, &projection);
    assert_eq!(messages, once);
}

#[test]
fn three_compactions_keep_first_requirement_once_after_latest_summary() {
    let mut manager = manager();
    let kept_id = manager
        .append_message(user_message("first turn", 1))
        .expect("message");
    append_requirement(&mut manager, "never drop requirement", "user", None);
    for index in 0..3 {
        manager
            .append_compaction(
                &format!("summary {index}"),
                Some(&kept_id),
                100.0 + index as f64,
                None,
                None,
                None,
            )
            .expect("compaction");
    }
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut messages = projection.messages.clone();
    apply_overlays(&mut messages, &branch, &projection);

    let overlays = overlay_texts(&standard_messages(&messages));
    assert_eq!(overlays.len(), 1, "{overlays:?}");
    assert!(overlays[0].contains("never drop requirement"));
    let summary_index = messages
        .iter()
        .position(|message| message.role() == "compactionSummary")
        .expect("compaction summary");
    let overlay_index = messages
        .iter()
        .position(|message| matches!(message, AgentMessage::Standard(Message::User(user)) if user.timestamp == 0))
        .expect("overlay");
    assert_eq!(overlay_index, summary_index + 1);
}

#[test]
fn correction_overlay_is_anchored_after_preceding_message() {
    let mut manager = manager();
    manager
        .append_message(user_message("first turn", 1))
        .expect("message");
    let first_id = append_requirement(&mut manager, "use tabs", "user", None);
    manager
        .append_message(user_message("second turn", 2))
        .expect("message");
    let new_id = append_requirement(&mut manager, "use spaces", "user", Some(&first_id));
    manager
        .append_message(user_message("third turn", 3))
        .expect("message");

    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut messages = projection.messages.clone();
    apply_overlays(&mut messages, &branch, &projection);

    let overlays = overlay_texts(&standard_messages(&messages));
    assert_eq!(overlays.len(), 1, "{overlays:?}");
    assert!(overlays[0].contains("kind=\"correction\""));
    assert!(overlays[0].contains("当前生效的用户要求："));
    assert!(overlays[0].contains("use spaces"));
    assert!(overlays[0].contains(&format!("已被 {new_id} 更正")));
    let anchor_index = messages
        .iter()
        .position(|message| matches!(message, AgentMessage::Standard(Message::User(user)) if user.timestamp == 2))
        .expect("second turn");
    let overlay_index = messages
        .iter()
        .position(|message| matches!(message, AgentMessage::Standard(Message::User(user)) if user.timestamp == 0))
        .expect("overlay");
    assert_eq!(overlay_index, anchor_index + 1);
}

#[test]
fn corrections_with_same_anchor_merge_to_latest() {
    let mut manager = manager();
    manager
        .append_message(user_message("only turn", 1))
        .expect("message");
    let first_id = append_requirement(&mut manager, "one", "user", None);
    let second_id = append_requirement(&mut manager, "two", "user", Some(&first_id));
    let third_id = append_requirement(&mut manager, "three", "user", Some(&second_id));

    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut messages = projection.messages.clone();
    apply_overlays(&mut messages, &branch, &projection);

    let overlays = overlay_texts(&standard_messages(&messages));
    assert_eq!(overlays.len(), 1, "{overlays:?}");
    assert!(overlays[0].contains("当前生效的用户要求：\n[用户]"));
    assert!(overlays[0].contains("three"));
    assert!(overlays[0].contains(&format!("已被 {second_id} 更正")));
    assert!(overlays[0].contains(&format!("已被 {third_id} 更正")));
    let anchor_index = messages
        .iter()
        .position(|message| matches!(message, AgentMessage::Standard(Message::User(user)) if user.timestamp == 1))
        .expect("only turn");
    let overlay_index = messages
        .iter()
        .position(|message| matches!(message, AgentMessage::Standard(Message::User(user)) if user.timestamp == 0))
        .expect("overlay");
    assert_eq!(overlay_index, anchor_index + 1);
}

#[test]
fn correction_without_preceding_message_lands_after_leading_system_messages() {
    let mut manager = manager();
    let first_id = append_requirement(&mut manager, "old", "user", None);
    append_requirement(&mut manager, "new", "user", Some(&first_id));
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut messages = vec![
        system_message("leading system"),
        AgentMessage::Standard(Message::System(SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text("second system".to_string()),
            sections: None,
            tools_added: None,
            tools_removed: None,
            timestamp: 0,
        })),
    ];
    apply_overlays(&mut messages, &branch, &projection);
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0].role(), "system");
    assert_eq!(messages[1].role(), "system");
    let AgentMessage::Standard(Message::User(overlay)) = &messages[2] else {
        panic!("expected overlay after leading system messages");
    };
    assert_eq!(overlay.timestamp, 0);
}

#[test]
fn real_user_message_with_marker_prefix_is_not_stripped() {
    let mut manager = manager();
    let kept_id = manager
        .append_message(user_message("discuss <kiana-requirements format", 1))
        .expect("message");
    append_requirement(&mut manager, "keep", "user", None);
    manager
        .append_compaction("summary", Some(&kept_id), 100.0, None, None, None)
        .expect("compaction");
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut messages = projection.messages.clone();
    let original_count = messages.len();
    apply_overlays(&mut messages, &branch, &projection);
    assert!(messages.len() >= original_count);
    assert!(messages.iter().any(|message| message.role() == "user"
        && get_message_text(message).contains("discuss <kiana-requirements format")));
}

#[test]
fn overlay_rebuild_with_extra_messages_is_idempotent_and_keeps_order() {
    let mut manager = manager();
    let anchor = manager
        .append_message(user_message("earlier", 1))
        .expect("anchor");
    append_requirement(&mut manager, "keep", "user", None);
    manager
        .append_compaction("summary", Some(&anchor), 100.0, None, None, None)
        .expect("compaction");
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut request = projection.messages.clone();
    request.retain(|message| message.role() != "user");
    assert!(request.len() < projection.messages.len());
    request.push(user_message("extension before", 2));
    request.push(user_message(
        "<kiana-requirements>user text</kiana-requirements>",
        3,
    ));
    request.push(user_message("extension after", 4));
    apply_overlays(&mut request, &branch, &projection);
    let once = request.clone();
    apply_overlays(&mut request, &branch, &projection);
    assert_eq!(request, once);
    assert_eq!(
        &request[request.len() - 3..],
        &[
            user_message("extension before", 2),
            user_message("<kiana-requirements>user text</kiana-requirements>", 3),
            user_message("extension after", 4)
        ]
    );
}

#[test]
fn projected_user_message_identical_to_overlay_survives_rebuilding() {
    let mut manager = manager();
    let anchor = manager
        .append_message(user_message("earlier", 1))
        .expect("anchor");
    append_requirement(&mut manager, "keep", "user", None);
    manager
        .append_compaction("summary", Some(&anchor), 100.0, None, None, None)
        .expect("compaction");
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut request = projection.messages.clone();
    apply_overlays(&mut request, &branch, &projection);
    let identical = request.into_iter().find(|message| matches!(message, AgentMessage::Standard(Message::User(user)) if user.timestamp == 0)).expect("overlay");
    manager
        .append_message(user_message("before canary", 2))
        .expect("before");
    manager
        .append_message(identical.clone())
        .expect("persist identical user message");
    manager
        .append_message(user_message("after canary", 3))
        .expect("after");
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut request = projection.messages.clone();
    apply_overlays(&mut request, &branch, &projection);
    assert_eq!(
        request
            .iter()
            .filter(|message| **message == identical)
            .count(),
        2
    );
    let position = request
        .iter()
        .position(|message| *message == user_message("before canary", 2))
        .expect("before");
    assert_eq!(request[position + 1], identical);
    assert_eq!(request[position + 2], user_message("after canary", 3));
    let once = request.clone();
    apply_overlays(&mut request, &branch, &projection);
    assert_eq!(request, once);
}

#[test]
fn identical_user_message_at_overlay_anchor_does_not_suppress_snapshot() {
    let mut manager = manager();
    let anchor = manager
        .append_message(user_message("earlier", 1))
        .expect("anchor");
    append_requirement(&mut manager, "keep", "user", None);
    manager
        .append_compaction("first", Some(&anchor), 100.0, None, None, None)
        .expect("compaction");
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut request = projection.messages.clone();
    apply_overlays(&mut request, &branch, &projection);
    let identical = request.into_iter().find(|message| matches!(message, AgentMessage::Standard(Message::User(user)) if user.timestamp == 0)).expect("overlay");
    let kept = manager
        .append_message(identical.clone())
        .expect("user message");
    manager
        .append_compaction("second", Some(&kept), 101.0, None, None, None)
        .expect("compaction");
    let branch = manager.get_branch(None);
    let projection = manager.build_session_projection();
    let mut request = projection.messages.clone();
    apply_overlays(&mut request, &branch, &projection);
    assert_eq!(
        request
            .iter()
            .filter(|message| **message == identical)
            .count(),
        2
    );
    let once = request.clone();
    apply_overlays(&mut request, &branch, &projection);
    assert_eq!(request, once);
}

#[test]
fn user_examples_survive_fresh_overlay_builds_in_each_session_state() {
    let examples = [
        "<kiana-requirements>\n周五只写草稿\n</kiana-requirements>",
        "<kiana-requirements>周五只写草稿</kiana-requirements>",
        "周五只写草稿",
        "讨论 <kiana-requirements>周五只写草稿</kiana-requirements>",
        "```xml\n<kiana-requirements>周五只写草稿</kiana-requirements>\n```",
        "<kiana-requirements>",
    ];
    for state in 0..4 {
        for example in examples {
            let mut manager = manager();
            let anchor = manager
                .append_message(user_message("earlier", 1))
                .expect("anchor");
            if state > 0 {
                let id = append_requirement(&mut manager, "earlier requirement", "user", None);
                if state == 2 {
                    manager
                        .append_compaction("summary", Some(&anchor), 100.0, None, None, None)
                        .expect("compaction");
                }
                if state == 3 {
                    append_requirement(&mut manager, "corrected", "user", Some(&id));
                }
            }
            // Zero is the timestamp used by request-only overlays, including in old sessions.
            let original = user_message(example, 0);
            manager.append_message(original.clone()).expect("example");
            let branch = manager.get_branch(None);
            let projection = manager.build_session_projection();
            assert!(
                projection.messages.contains(&original),
                "state {state}: {example}"
            );
            let mut first = projection.messages.clone();
            apply_overlays(&mut first, &branch, &projection);
            let mut second = projection.messages.clone();
            apply_overlays(&mut second, &branch, &projection);
            assert_eq!(first, second, "state {state}: {example}");
            assert!(first.contains(&original), "state {state}: {example}");
        }
    }
}

#[test]
fn format_text_and_json_describe_active_history_and_sources() {
    let mut manager = manager();
    let first_id = append_requirement(&mut manager, "use tabs", "user", None);
    let second_id = append_requirement(&mut manager, "use spaces", "user", Some(&first_id));
    append_requirement(&mut manager, "nightly task", "scheduled", None);
    append_requirement(&mut manager, "extension notice", "system", None);
    let branch = manager.get_branch(None);
    let list = RequirementList::fold(&branch);

    let text = format_text(&list);
    assert!(text.starts_with("Active user requirements"));
    assert!(text.contains("use spaces"));
    assert!(text.contains("History (not active)"));
    assert!(text.contains(&format!("(superseded by {second_id})")));
    assert!(text.contains("(scheduled; not a user requirement)"));
    assert!(text.contains("(system; not a user requirement)"));
    assert!(
        text.ends_with(
            "New and old entries are both kept; check against active user requirements."
        )
    );

    let parsed: Value = serde_json::from_str(&format_json(&list)).expect("json");
    assert_eq!(parsed["schemaVersion"], json!(1));
    let entries = parsed["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 4);
    assert_eq!(
        parsed["activeUserRequirementIds"],
        json!([second_id.clone()])
    );
    let first = entries
        .iter()
        .find(|entry| entry["id"] == json!(first_id))
        .expect("first entry");
    assert_eq!(first["supersededBy"], json!(second_id));
    assert_eq!(first["active"], json!(false));
    let second = entries
        .iter()
        .find(|entry| entry["id"] == json!(second_id))
        .expect("second entry");
    assert_eq!(second["corrects"], json!(first_id));
    assert_eq!(second["active"], json!(true));
    let scheduled = entries
        .iter()
        .find(|entry| entry["source"] == json!("scheduled"))
        .expect("scheduled entry");
    assert_eq!(scheduled["active"], json!(false));
    assert!(scheduled.get("corrects").is_none());
    assert!(scheduled.get("supersededBy").is_none());
}

async fn prompt_and_capture(harness: &Harness, prompt: &str) -> Context {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&captured);
    let response = match faux_text_response("done") {
        FauxResponseStep::Message(message) => message,
        FauxResponseStep::Factory(_) => panic!("fixture expects scripted message"),
    };
    harness.set_responses(vec![FauxResponseStep::message_factory(move |request| {
        sink.lock().unwrap().push(request.context.0);
        std::future::ready(response.clone())
    })]);
    harness
        .session
        .prompt(prompt.to_string(), PromptOptions::default())
        .await
        .expect("prompt");
    assert_eq!(harness.get_pending_response_count(), 0);
    let mut requests = std::mem::take(&mut *captured.lock().unwrap());
    assert_eq!(requests.len(), 1);
    requests.remove(0)
}

#[tokio::test]
async fn harness_whole_requirement_examples_reach_both_model_requests() {
    run(async {
        for example in [
            "<kiana-requirements>\n周五只写草稿\n</kiana-requirements>",
            "<kiana-requirements>周五只写草稿</kiana-requirements>",
            "周五只写草稿",
            "讨论 <kiana-requirements>周五只写草稿</kiana-requirements>",
            "```xml\n<kiana-requirements>周五只写草稿</kiana-requirements>\n```",
            "<kiana-requirements>",
        ] {
            let harness = create_harness(HarnessOptions::default()).await;
            let first = prompt_and_capture(&harness, example).await;
            assert!(harness.session.active_user_requirements().iter().any(|entry| entry.text == example));
            assert!(user_texts_in_context(&first).iter().any(|text| text == example));
            let second = prompt_and_capture(&harness, "请接着核对刚才贴的原文。").await;
            assert!(user_texts_in_context(&second).iter().any(|text| text == example));
            assert!(user_texts_in_context(&second).iter().any(|text| text == "请接着核对刚才贴的原文。"));
            assert!(harness.session_entries().iter().any(|entry| matches!(entry, SessionEntry::Message(message) if get_message_text(&message.message) == example)));
            harness.cleanup();
        }
    }).await;
}

#[tokio::test]
async fn withdrawn_and_pending_queue_entries_are_absent_from_reopened_compaction() {
    run(async {
        let temp = tempfile::tempdir().expect("temporary session directory");
        let dir = temp.path().to_str().expect("UTF-8 test directory");
        let mut manager = SessionManager::create(dir, Some(dir), None).expect("session manager");
        let kept_id = manager
            .append_message(user_msg("initial question"))
            .unwrap();
        append_requirement(&mut manager, "delivered requirement", "user", None);
        append_requirement(&mut manager, "automated notice", "system", None);
        manager
            .append_message(assistant_msg("initial answer"))
            .unwrap();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;
        let session = &harness.session;

        session
            .steer("single withdrawal".into(), None, None)
            .await
            .unwrap();
        let (steering, _) = session.queued_user_messages();
        assert!(session.remove_queued_user_message(PendingMessageKind::Steering, steering[0].id));
        session
            .steer("cleared steering".into(), None, None)
            .await
            .unwrap();
        session
            .follow_up("cleared follow-up".into(), None, None)
            .await
            .unwrap();
        let (steering, follow_up) = session.clear_queue();
        assert_eq!(steering, ["cleared steering"]);
        assert_eq!(follow_up, ["cleared follow-up"]);
        session
            .follow_up("unsubmitted original".into(), None, None)
            .await
            .unwrap();
        let (_, follow_up) = session.queued_user_messages();
        assert!(
            session
                .edit_queued_user_message(
                    PendingMessageKind::FollowUp,
                    follow_up[0].id,
                    "pending edit".into()
                )
                .unwrap()
        );
        assert_eq!(session.get_follow_up_messages(), ["pending edit"]);
        assert_eq!(session.pending_message_count(), 1);

        session
            .with_session_manager_mut(|manager| {
                manager.append_compaction(
                    "compact history",
                    Some(&kept_id),
                    100.0,
                    None,
                    None,
                    None,
                )
            })
            .expect("compaction");
        let transcript = session.session_file().expect("transcript");
        let reader = SessionManager::open_read_only(&transcript, Some(dir), None)
            .expect("reopen transcript");
        let branch = reader.get_branch(None);
        let list = RequirementList::fold(&branch);
        assert_eq!(
            list.entries()
                .iter()
                .map(|entry| (entry.text.as_str(), entry.source))
                .collect::<Vec<_>>(),
            [
                ("delivered requirement", RequirementSource::User),
                ("automated notice", RequirementSource::System)
            ]
        );
        let projection = reader.build_session_projection();
        let mut messages = projection.messages.clone();
        apply_overlays(&mut messages, &branch, &projection);
        let overlays = overlay_texts(&standard_messages(&messages));
        assert_eq!(overlays.len(), 1);
        assert!(overlays[0].contains("delivered requirement"));
        for unsent in [
            "single withdrawal",
            "cleared steering",
            "cleared follow-up",
            "unsubmitted original",
            "pending edit",
        ] {
            assert!(
                messages
                    .iter()
                    .all(|message| !get_message_text(message).contains(unsent))
            );
        }
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn harness_records_queued_requirements_only_when_delivered() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        session.set_follow_up_mode(QueueMode::OneAtATime);
        session
            .steer("cleared steering".into(), None, None)
            .await
            .unwrap();
        session
            .follow_up("cleared follow-up".into(), None, None)
            .await
            .unwrap();
        let (cleared_steering, cleared_follow_up) = session.clear_queue_with_attachments();
        assert_eq!((cleared_steering.len(), cleared_follow_up.len()), (1, 1));

        session
            .steer("same input".into(), None, Some(InputSource::Rpc))
            .await
            .unwrap();
        session
            .follow_up("same input".into(), None, Some(InputSource::Extension))
            .await
            .unwrap();
        session
            .follow_up("old text".into(), None, None)
            .await
            .unwrap();
        session
            .follow_up("deleted input".into(), None, None)
            .await
            .unwrap();
        let (_, follow_ups) = session.queued_user_messages();
        assert!(
            session
                .edit_queued_user_message(
                    PendingMessageKind::FollowUp,
                    follow_ups[1].id,
                    "edited input".into()
                )
                .unwrap()
        );
        assert!(session.remove_queued_user_message(PendingMessageKind::FollowUp, follow_ups[2].id));
        assert!(session.requirement_list().is_empty());

        let observed = Arc::new(Mutex::new(Vec::new()));
        let response = faux_assistant_message("done", Default::default());
        harness.set_responses(
            (0..3)
                .map(|_| {
                    let session = session.clone();
                    let observed = Arc::clone(&observed);
                    let response = response.clone();
                    FauxResponseStep::message_factory(move |_| {
                        observed.lock().unwrap().push(session.requirement_list());
                        std::future::ready(response.clone())
                    })
                })
                .collect(),
        );
        session
            .prompt("start".into(), Default::default())
            .await
            .unwrap();

        let snapshots = observed.lock().unwrap();
        let expected = [
            ("start", RequirementSource::User),
            ("same input", RequirementSource::User),
            ("same input", RequirementSource::System),
            ("edited input", RequirementSource::User),
        ];
        assert_eq!(snapshots.len(), 3);
        for (index, snapshot) in snapshots.iter().enumerate() {
            let delivered = snapshot
                .entries()
                .iter()
                .map(|entry| (entry.text.as_str(), entry.source))
                .collect::<Vec<_>>();
            assert_eq!(delivered.as_slice(), &expected[..index + 2]);
        }
        assert_eq!(session.pending_message_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn harness_does_not_record_a_queued_requirement_when_its_message_write_fails() {
    run(async {
        let temp = tempfile::tempdir().expect("temporary session directory");
        let dir = temp.path().to_str().expect("UTF-8 test directory");
        let manager = SessionManager::create(dir, Some(dir), None).expect("session manager");
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        prompt_and_capture(&harness, "materialize the transcript").await;
        let transcript = std::path::PathBuf::from(session.session_file().expect("transcript"));
        let parked = transcript.with_extension("parked");

        let queued = "queued message with failed write";
        session.steer(queued.into(), None, None).await.unwrap();
        let subscription = session.agent().subscribe(Arc::new(move |event, _| {
            // The session's earlier subscriber writes MessageEnd while the file is absent.
            // Restore it before the delivery callback, so a separate requirement write would work.
            match event {
                AgentEvent::MessageStart { message } if get_message_text(&message) == queued => {
                    std::fs::rename(&transcript, &parked).expect("hide transcript");
                }
                AgentEvent::MessageEnd { message } if get_message_text(&message) == queued => {
                    std::fs::rename(&parked, &transcript).expect("restore transcript");
                }
                _ => {}
            }
            Box::pin(async {})
        }));
        harness.set_responses(vec![faux_text_response("unexpected response")]);

        let error = session
            .prompt("begin the next turn".into(), Default::default())
            .await
            .unwrap_err();
        subscription.unsubscribe();
        assert!(
            error
                .to_string()
                .contains("Session file was removed while open"),
            "{error}"
        );
        assert!(
            session
                .requirement_list()
                .entries()
                .iter()
                .all(|entry| entry.text != queued)
        );
        assert!(!harness.session_entries().iter().any(|entry| matches!(
            entry,
            SessionEntry::Message(message) if get_message_text(&message.message) == queued
        )));
        harness.cleanup();
    })
    .await;
}

#[test]
fn harness_keeps_persisted_queued_requirement_when_later_listener_is_cancelled() {
    let temp = tempfile::tempdir().expect("temporary session directory");
    let dir = temp.path().to_str().expect("UTF-8 test directory");
    let manager = SessionManager::create(dir, Some(dir), None).expect("session manager");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let queued = "queued message before listener cancellation";
    let (harness, subscription) = runtime.block_on(run(async {
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;
        prompt_and_capture(&harness, "materialize the transcript").await;
        let session = &harness.session;
        session.steer(queued.into(), None, None).await.unwrap();

        let blocked = Arc::new(tokio::sync::Notify::new());
        let reached_listener = Arc::clone(&blocked);
        let agent = session.agent();
        let subscription = agent.subscribe(Arc::new(move |event, _| {
            let reached_listener = Arc::clone(&reached_listener);
            Box::pin(async move {
                if matches!(event, AgentEvent::MessageEnd { message } if get_message_text(&message) == queued) {
                    reached_listener.notify_one();
                    std::future::pending::<()>().await;
                }
            })
        }));
        harness.set_responses(vec![faux_text_response("unexpected response")]);
        let session = session.clone();
        let prompt = tokio::task::spawn_local(async move {
            session.prompt("begin the next turn".into(), Default::default()).await
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), blocked.notified())
            .await
            .expect("later listener entered after session persistence");
        assert!(!prompt.is_finished(), "later listener must still be suspended");
        assert!(harness.session_entries().iter().any(|entry| matches!(
            entry,
            SessionEntry::Message(message) if get_message_text(&message.message) == queued
        )));
        agent.abort();
        prompt.abort();
        (harness, subscription)
    }));
    // Agent runs on a spawned runtime task even when its caller stops waiting.
    // Shutting down the runtime drops that task with MessageEnd still suspended.
    drop(runtime);
    subscription.unsubscribe();

    let transcript = harness.session.session_file().expect("transcript");
    let reader = SessionManager::open_read_only(&transcript, Some(dir), None)
        .expect("reopen transcript after cancellation");
    let requirements = RequirementList::fold(&reader.get_branch(None));
    let mut queued_entries = requirements
        .entries()
        .iter()
        .filter(|entry| entry.text == queued);
    assert_eq!(
        queued_entries.next().map(|entry| entry.source),
        Some(RequirementSource::User)
    );
    assert!(queued_entries.next().is_none());
    harness.cleanup();
}

#[tokio::test]
async fn harness_three_compactions_keep_first_round_requirement() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let first_request =
            prompt_and_capture(&harness, "first requirement: always use tabs").await;
        assert!(
            overlay_texts(&first_request.messages).is_empty(),
            "uncompacted session must not inject requirement overlay"
        );
        let list = harness.session.requirement_list();
        assert_eq!(list.entries().len(), 1);
        assert_eq!(
            list.active_user_requirements()[0].text,
            "first requirement: always use tabs"
        );

        let kept_id = harness
            .session_entries()
            .into_iter()
            .find_map(|entry| match entry {
                SessionEntry::Message(message) if message.message.role() == "user" => {
                    Some(message.id)
                }
                _ => None,
            })
            .expect("first user message");
        for index in 0..3 {
            harness
                .session
                .with_session_manager_mut(|manager| {
                    manager.append_compaction(
                        &format!("summary {index}"),
                        Some(&kept_id),
                        100.0 + index as f64,
                        None,
                        None,
                        None,
                    )
                })
                .expect("compaction");
        }
        harness.session.refresh_context();

        let request = prompt_and_capture(&harness, "continue after compaction").await;
        let overlays = overlay_texts(&request.messages);
        assert_eq!(overlays.len(), 1, "{overlays:?}");
        assert!(overlays[0].contains("kind=\"compaction\""));
        assert!(overlays[0].contains("first requirement: always use tabs"));
        // Provider requests contain the converted summary as a user message.
        let summary_index = request
            .messages
            .iter()
            .position(|message| {
                matches!(message, Message::User(UserMessage { content: UserContent::Blocks(blocks), .. })
                    if blocks.iter().any(|block| matches!(block, UserContentBlock::Text(text)
                        if text.text.contains("<summary>\nsummary 2\n</summary>"))))
            })
            .expect("latest compaction summary in provider request");
        let overlay_index = request
            .messages
            .iter()
            .position(|message| matches!(message, Message::User(user) if user.timestamp == 0))
            .expect("overlay");
        assert_eq!(overlay_index, summary_index + 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn harness_correction_keeps_old_entry_and_checks_against_new_one() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let _ = prompt_and_capture(&harness, "use tabs").await;
        let old_id = harness.session.active_user_requirements()[0].id.clone();
        let events_before = harness.events_of_type("entry_appended").len();
        let new_id = harness
            .session
            .correct_requirement(&old_id, "use spaces")
            .expect("correct requirement");
        assert_eq!(
            harness.events_of_type("entry_appended").len(),
            events_before + 1
        );

        let list = harness.session.requirement_list();
        assert_eq!(list.entries().len(), 2);
        let old = list.get(&old_id).expect("old entry");
        assert_eq!(old.text, "use tabs");
        assert_eq!(old.superseded_by.as_deref(), Some(new_id.as_str()));
        let active = list.active_user_requirements();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, new_id);
        assert_eq!(active[0].text, "use spaces");

        let request = prompt_and_capture(&harness, "continue").await;
        let overlays = overlay_texts(&request.messages);
        assert_eq!(overlays.len(), 1, "{overlays:?}");
        assert!(overlays[0].contains("kind=\"correction\""));
        assert!(overlays[0].contains("当前生效的用户要求：\n[用户]"));
        assert!(overlays[0].contains("use spaces"));
        assert!(overlays[0].contains(&format!("已被 {new_id} 更正")));

        assert!(harness.session.correct_requirement("missing", "x").is_err());
        assert!(harness.session.correct_requirement(&old_id, "x").is_err());
        assert!(harness.session.correct_requirement(&new_id, "   ").is_err());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn harness_scheduled_turn_is_not_a_user_requirement() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .prompt_scheduled(
                "nightly report".to_string(),
                PromptOptions {
                    source: Some(InputSource::Extension),
                    ..Default::default()
                },
            )
            .await
            .expect("scheduled prompt");
        assert_eq!(harness.get_pending_response_count(), 0);

        let list = harness.session.requirement_list();
        assert_eq!(list.entries().len(), 1);
        assert_eq!(list.entries()[0].source, RequirementSource::Scheduled);
        assert_eq!(list.entries()[0].text, "nightly report");
        assert!(list.active_user_requirements().is_empty());

        let kept_id = harness
            .session_entries()
            .into_iter()
            .find_map(|entry| match entry {
                SessionEntry::Message(message) => Some(message.id),
                _ => None,
            })
            .expect("scheduled message");
        harness
            .session
            .with_session_manager_mut(|manager| {
                manager.append_compaction("summary", Some(&kept_id), 100.0, None, None, None)
            })
            .expect("compaction");
        harness.session.refresh_context();
        let request = prompt_and_capture(&harness, "normal user turn").await;
        let overlays = overlay_texts(&request.messages);
        assert_eq!(overlays.len(), 1, "{overlays:?}");
        assert!(overlays[0].contains("当前生效的用户要求：无"));
        assert!(overlays[0].contains("[定时任务]"));
        assert!(overlays[0].contains("nightly report"));
        assert!(!overlays[0].contains("当前生效的用户要求：\n[用户]"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn harness_requirements_command_views_json_and_corrects() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let _ = prompt_and_capture(&harness, "use tabs").await;
        let old_id = harness.session.active_user_requirements()[0].id.clone();

        let empty_usage = execute_command(&harness.session, "bogus").unwrap_err();
        assert_eq!(empty_usage, REQUIREMENTS_COMMAND_USAGE);
        assert_eq!(
            execute_command(&harness.session, "correct").unwrap_err(),
            REQUIREMENTS_COMMAND_USAGE
        );
        assert_eq!(
            execute_command(&harness.session, "--json extra").unwrap_err(),
            REQUIREMENTS_COMMAND_USAGE
        );

        let text = execute_command(&harness.session, "").expect("text output");
        assert!(text.contains("use tabs"));
        let json_text = execute_command(&harness.session, "--json").expect("json output");
        let parsed: Value = serde_json::from_str(&json_text).expect("json");
        assert_eq!(parsed["activeUserRequirementIds"], json!([old_id.clone()]));

        let result = execute_command(&harness.session, &format!("correct {old_id} use spaces"))
            .expect("correct command");
        let new_id = harness.session.active_user_requirements()[0].id.clone();
        assert_eq!(
            result,
            format!("Corrected requirement {old_id} with {new_id}.")
        );
        let list = harness.session.requirement_list();
        assert_eq!(list.entries().len(), 2);
        assert_eq!(list.active_user_requirements()[0].text, "use spaces");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn harness_plain_session_keeps_request_prefix_without_overlay() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let first = prompt_and_capture(&harness, "remember my requirement").await;
        let second = prompt_and_capture(&harness, "follow up").await;
        assert!(overlay_texts(&first.messages).is_empty());
        assert!(overlay_texts(&second.messages).is_empty());
        assert_eq!(harness.session.requirement_list().entries().len(), 2);
        assert!(second.messages.len() >= first.messages.len());
        assert_eq!(
            &second.messages[..first.messages.len()],
            &first.messages[..],
            "requirement recording must not add messages to the cached prefix"
        );
        harness.cleanup();
    })
    .await;
}
