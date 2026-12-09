use kiana_policy::hooks::{HookEvent, HookInput};
use serde_json::json;

#[test]
fn pre_tool_use_json_is_byte_stable() {
    let input = HookInput::new(HookEvent::PreToolUse, "sess-1", "/project")
        .with_transcript_path("/tmp/transcript.jsonl")
        .with_permission_mode("default")
        .with_agent("a1", "general")
        .with_tool_call("bash", json!({ "command": "git status" }))
        .with_tool_use_id("call_1");
    let output = input.to_json_string();

    insta::assert_snapshot!(output);
    let tool_use_id = output.find(r#""tool_use_id":"#).expect("应包含工具调用 ID");
    let tool_input = output.find(r#""tool_input":"#).expect("应包含工具参数");
    assert!(tool_use_id < tool_input);
}

#[test]
fn subagent_stop_json_has_agent_fields() {
    let input = HookInput::new(HookEvent::SubagentStop, "sess-1", "/project")
        .with_agent("a1", "general")
        .with_agent_transcript_path("/tmp/agent-a1.jsonl")
        .with_stop_hook_active(true)
        .with_last_assistant_message("done");
    let output = input.to_json_string();

    insta::assert_snapshot!(output);
    assert!(output.contains(r#""stop_hook_active":true"#));
    assert_eq!(input.matcher_subject(), Some("general"));
}

#[test]
fn notification_json_has_message_and_type() {
    let input = HookInput::new(HookEvent::Notification, "sess-1", "/project").with_notification(
        "permission_prompt",
        "需要批准 bash 调用",
        "权限请求",
    );
    let output = input.to_json_string();

    insta::assert_snapshot!(output);
    assert!(output.contains(r#""message":"需要批准 bash 调用""#));
    assert!(output.contains(r#""title":"权限请求""#));
    assert!(output.contains(r#""notification_type":"permission_prompt""#));
    assert_eq!(input.matcher_subject(), Some("permission_prompt"));
}

#[test]
fn permission_request_json_has_suggestions() {
    let input = HookInput::new(HookEvent::PermissionRequest, "sess-1", "/project")
        .with_tool_call("bash", json!({ "command": "rm -rf build" }))
        .with_permission_suggestions(json!([{ "type": "addRules", "toolName": "bash" }]));
    let output = input.to_json_string();

    insta::assert_snapshot!(output);
    assert!(output.contains(r#""permission_suggestions":[{"type":"addRules","toolName":"bash"}]"#));
    assert_eq!(input.matcher_subject(), Some("bash"));
}

#[test]
fn v1_field_subset_unchanged() {
    let input = HookInput::new(HookEvent::PreToolUse, "sess-1", "/project")
        .with_transcript_path("/tmp/transcript.jsonl")
        .with_permission_mode("default")
        .with_tool_call("bash", json!({ "command": "git status" }));

    insta::assert_snapshot!(input.to_json_string());
}

#[test]
fn all_events_serialize_without_null() {
    for event in HookEvent::ALL {
        let output = HookInput::new(event, "sess-1", "/project").to_json_string();
        assert!(!output.contains("null"), "{event}");
        assert!(output.contains(&format!(r#""hook_event_name":"{event}""#)));
    }
}
