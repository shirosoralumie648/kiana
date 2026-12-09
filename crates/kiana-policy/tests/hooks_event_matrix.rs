use kiana_json::stringify_pretty;
use kiana_policy::hooks::HookEvent;
use serde_json::{Value, json};

#[test]
fn event_metadata_matrix_matches_snapshot() {
    let rows = HookEvent::ALL
        .into_iter()
        .map(|event| {
            let metadata = event.metadata();
            json!({
                "name": metadata.name,
                "matcher_field": metadata.matcher_field,
                "blocks_on_exit_two": metadata.blocks_on_exit_two,
                "feedback_on_exit_two": metadata.feedback_on_exit_two,
                "plain_stdout_is_context": metadata.plain_stdout_is_context,
                "accepts_additional_context": metadata.accepts_additional_context,
                "requires_tool_name": metadata.requires_tool_name,
                "required_input_fields": metadata.required_input_fields,
            })
        })
        .collect();

    insta::assert_snapshot!(stringify_pretty(&Value::Array(rows), 2));
}

#[test]
fn all_events_roundtrip_names() {
    assert_eq!(HookEvent::ALL.len(), 15);
    for event in HookEvent::ALL {
        let name = event.as_str();
        assert_eq!(HookEvent::from_name(name), Some(event));
        assert_eq!(event.to_string(), name);
        assert_eq!(name.parse::<HookEvent>().ok(), Some(event));
    }
}

#[test]
fn new_event_metadata_matches_spec() {
    let cases: [(HookEvent, &str, bool, &[&str]); 4] = [
        (
            HookEvent::SubagentStart,
            "agent_type",
            false,
            &["agent_id", "agent_type"],
        ),
        (
            HookEvent::SubagentStop,
            "agent_type",
            true,
            &[
                "agent_id",
                "agent_type",
                "agent_transcript_path",
                "stop_hook_active",
                "last_assistant_message",
            ],
        ),
        (
            HookEvent::PermissionRequest,
            "tool_name",
            true,
            &["tool_name", "tool_input", "permission_suggestions"],
        ),
        (
            HookEvent::Notification,
            "notification_type",
            false,
            &["message", "notification_type"],
        ),
    ];

    for (event, matcher_field, blocks_on_exit_two, required_input_fields) in cases {
        assert_eq!(event.matcher_field(), Some(matcher_field), "{event}");
        assert_eq!(event.blocks_on_exit_two(), blocks_on_exit_two, "{event}");
        assert_eq!(
            event.metadata().required_input_fields,
            required_input_fields,
            "{event}"
        );
    }
}
