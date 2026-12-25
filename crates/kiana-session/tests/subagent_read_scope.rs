use crate::common;

use common::{
    HarnessOptions, create_harness, faux_text_response, faux_tool_response, get_message_text,
    get_tool_result, run, settings_from_json,
};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{FauxResponseStep, faux_tool_call};
use kiana_ai::types::{JsonObject, Message, StopReason};
use kiana_session::subagent::SubagentTerminal;
use kiana_tools::read::FILE_UNCHANGED_STUB;
use serde_json::json;

fn read_file(path: &str) -> FauxResponseStep {
    let arguments = JsonObject::from_iter([("path".to_owned(), json!(path))]);
    faux_tool_response(faux_tool_call("read", arguments), StopReason::ToolUse)
}

#[tokio::test]
async fn each_subagent_has_its_own_read_baseline_and_uses_the_session_text_settings() {
    run(async {
        const PATH: &str = "read-scope.txt";
        const TEXT: &str = "alpha\nbeta";
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "tools": {"read": {"lineNumbers": false, "unchangedStub": true}}
            }))),
            ..Default::default()
        })
        .await;
        std::fs::write(harness.temp_dir.path().join(PATH), TEXT).unwrap();

        harness.set_responses(vec![read_file(PATH), faux_text_response("read by parent")]);
        harness
            .session
            .prompt("Read the notes".to_owned(), Default::default())
            .await
            .unwrap();
        let parent_read = get_tool_result(&harness, "read");
        assert!(!parent_read.is_error);
        assert_eq!(
            get_message_text(&AgentMessage::Standard(Message::ToolResult(parent_read))),
            TEXT
        );

        for _ in 0..2 {
            harness.set_responses(vec![
                read_file(PATH),
                read_file(PATH),
                faux_text_response("read by child"),
            ]);
            let child = harness
                .session
                .spawn_named_subagent("reviewer", Default::default(), "Read the notes twice", None)
                .await
                .expect("run subagent with the registered read tool");
            assert_eq!(child.terminal.terminal, SubagentTerminal::Completed);
            let reads: Vec<_> = child
                .messages
                .iter()
                .filter_map(|message| match message {
                    AgentMessage::Standard(Message::ToolResult(result))
                        if result.tool_name == "read" =>
                    {
                        assert!(!result.is_error, "{}", get_message_text(message));
                        Some(get_message_text(message))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(reads, [TEXT, FILE_UNCHANGED_STUB]);
        }

        harness.cleanup();
    })
    .await;
}
