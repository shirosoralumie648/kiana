use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Context, Message, StopReason, SystemContent,
    SystemMessage, TextContent, ThinkingContent, ToolCall, ToolResultMessage, UserContent,
    UserContentBlock, UserMessage,
};
use kiana_ai::utils::estimate::estimate_message_tokens;
use kiana_session_core::compaction::{CliffOptions, CliffResult, CompactionMode, cliff_compact};
use serde_json::{Value, json};

fn options(token_budget: u64) -> CliffOptions {
    CliffOptions {
        token_budget,
        keep_recent_turns: 1,
    }
}

fn user(text: &str) -> Message {
    Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Text(text.into()),
        timestamp: 0,
    })
}

fn system(text: &str) -> Message {
    Message::System(SystemMessage {
        role: Default::default(),
        content: SystemContent::Text(text.into()),
        sections: None,
        tools_added: None,
        tools_removed: None,
        timestamp: 0,
    })
}

fn assistant(content: Vec<AssistantContentBlock>) -> Message {
    Message::Assistant(AssistantMessage {
        model: "reasoning-model".into(),
        content,
        stop_reason: StopReason::Stop,
        ..Default::default()
    })
}

fn thinking(text: &str, signature: Option<&str>) -> AssistantContentBlock {
    AssistantContentBlock::Thinking(ThinkingContent {
        thinking: text.into(),
        thinking_signature: signature.map(String::from),
        ..Default::default()
    })
}

fn call(id: &str, name: &str, arguments: Value) -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: serde_json::from_value(arguments).unwrap(),
        ..Default::default()
    })
}

fn result(id: &str, name: &str, text: &str, is_error: bool) -> Message {
    Message::ToolResult(ToolResultMessage {
        role: Default::default(),
        tool_call_id: id.into(),
        tool_name: name.into(),
        content: vec![UserContentBlock::Text(TextContent {
            text: text.into(),
            ..Default::default()
        })],
        details: None,
        usage: None,
        nested_calls: None,
        is_error,
        timestamp: 0,
        duration_ms: None,
    })
}

fn records(result: &CliffResult) -> Vec<Value> {
    let Message::User(UserMessage {
        content: UserContent::Text(text),
        ..
    }) = &result.context.messages[result.compacted_message_index]
    else {
        panic!("expected a Cliff excerpt block");
    };
    text.lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn compacts_at_the_exact_threshold_and_keeps_anchors_and_recent_round() {
    let mut context = Context {
        messages: vec![
            system("system anchor"),
            user("first task\n😀"),
            assistant(vec![call("old", "read", json!({"path": "old.txt"}))]),
            result("old", "read", &"x".repeat(4_000), false),
        ],
        ..Context::default()
    };
    context.messages.extend([
        user("recent input\n😀"),
        assistant(vec![call("recent", "read", json!({"path": "recent.txt"}))]),
        result("recent", "read", &"y".repeat(510), false),
    ]);
    let unchanged = context.clone();
    let tokens = context.messages.iter().map(estimate_message_tokens).sum();
    assert_eq!(CompactionMode::default(), CompactionMode::Summarization);
    assert!(cliff_compact(&context, None, options(tokens + 1)).is_none());
    let compacted = cliff_compact(&context, None, options(tokens)).unwrap();
    assert_eq!(context, unchanged);
    assert_eq!(compacted.context.messages[..2], context.messages[..2]);
    assert_eq!(compacted.context.messages[3..], context.messages[4..]);
    assert_eq!(compacted.compacted_message_index, 2);
    assert_eq!(compacted.tool_signatures[0].id, "old");
}

#[test]
fn retains_small_output_and_last_successful_exact_signature() {
    let small = "🦀".repeat(500);
    let thinking_text = "界".repeat(301);
    let oversized_output = "b".repeat(501);
    let latest_arguments = json!({"file_path": "src/lib.rs", "offset": 9007199254740993_u64,
        "options": {"nested": ["a\nb", true, null]}});
    let context = Context {
        system_prompt: Some("unchanged system".into()),
        messages: vec![
            user("first task"),
            assistant(vec![call("old", "write", json!({"path": "./src/lib.rs"}))]),
            result("old", "write", &"a".repeat(5_000), false),
            assistant(vec![
                thinking(&thinking_text, None),
                AssistantContentBlock::Thinking(ThinkingContent {
                    thinking: "redacted plaintext".into(),
                    redacted: Some(true),
                    ..Default::default()
                }),
                call("last-success", "read", latest_arguments.clone()),
            ]),
            result("last-success", "read", &small, false),
            assistant(vec![call("overflow", "read", json!({"path": "other.rs"}))]),
            result("overflow", "read", &oversized_output, false),
            assistant(vec![call("failed", "read", json!({"path": "src/lib.rs"}))]),
            result("failed", "read", "failed", true),
            assistant(vec![]),
        ],
        ..Context::default()
    };
    let compacted = cliff_compact(&context, None, options(1)).unwrap();
    assert_eq!(compacted.context.system_prompt, context.system_prompt);
    let entries = records(&compacted);
    assert_eq!(compacted.tool_signatures.len(), 2);
    assert_eq!(compacted.tool_signatures[0].id, "last-success");
    let expected_ids: Vec<_> = entries
        .iter()
        .filter(|entry| entry["kind"] == "toolCall")
        .map(|entry| entry["signature"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(expected_ids, ["last-success", "overflow"]);
    let read = entries
        .iter()
        .find(|entry| entry["signature"]["id"] == "last-success")
        .unwrap();
    assert_eq!(read["signature"]["arguments"], latest_arguments);
    let output = entries
        .iter()
        .find(|entry| entry["id"] == "last-success")
        .unwrap();
    assert_eq!(output["content"][0]["text"], small);
    assert!(entries.iter().all(|entry| entry["id"] != "overflow"));
    let thought = entries
        .iter()
        .find(|entry| entry["kind"] == "thinking")
        .unwrap();
    assert_eq!(thought["text"].as_str().unwrap().chars().count(), 300);
    assert!(
        entries
            .iter()
            .all(|entry| entry["text"] != "redacted plaintext")
    );
}

#[test]
fn successive_cliffs_discard_the_previous_block() {
    let initial = Context {
        messages: vec![
            user("first task"),
            assistant(vec![call("first-cliff", "read", json!({"path": "first"}))]),
            result("first-cliff", "read", &"a".repeat(4_000), false),
            assistant(vec![]),
        ],
        ..Context::default()
    };
    let first = cliff_compact(&initial, None, options(1)).unwrap();
    assert_eq!(first.tool_signatures[0].id, "first-cliff");
    let previous_block = Some(first.compacted_message_index);
    let mut context = first.context;
    context.messages.extend([
        assistant(vec![call("next-cliff", "read", json!({"path": "second"}))]),
        result("next-cliff", "read", &"b".repeat(4_000), false),
        assistant(vec![]),
    ]);
    assert!(cliff_compact(&context, previous_block, options(u64::MAX)).is_none());
    assert!(cliff_compact(&context, Some(0), options(1)).is_none());
    let second = cliff_compact(&context, previous_block, options(1)).unwrap();
    assert_eq!(second.tool_signatures.len(), 1);
    assert_eq!(second.tool_signatures[0].id, "next-cliff");
    assert_eq!(records(&second).len(), 1);
}

#[test]
fn latest_signed_reasoning_is_transplanted_byte_for_byte_to_unsigned_survivors() {
    let latest = thinking(&"界".repeat(400), Some("latest opaque signature"));
    let context = Context {
        messages: vec![
            user("first task"),
            assistant(vec![thinking("older", Some("old-signature"))]),
            assistant(vec![
                latest.clone(),
                call("old", "read", json!({"path": "old.txt"})),
            ]),
            result("old", "read", &"x".repeat(7_000), false),
            assistant(vec![thinking("unsigned new thought", None)]),
        ],
        ..Context::default()
    };
    let compacted = cliff_compact(&context, None, options(1)).unwrap();
    let Some(Message::Assistant(assistant)) = compacted.context.messages.last() else {
        panic!("expected a surviving assistant");
    };
    assert_eq!(assistant.content[0], latest);
    assert_eq!(assistant.content[1], thinking("unsigned new thought", None));
    for signature in [None, Some("destination signature")] {
        let mut context = context.clone();
        let Some(Message::Assistant(destination)) = context.messages.last_mut() else {
            unreachable!();
        };
        if signature.is_none() {
            destination.model = "different-model".into();
        }
        destination.content = vec![thinking("destination", signature)];
        let preserved = cliff_compact(&context, None, options(1)).unwrap();
        assert_eq!(preserved.context.messages.last(), context.messages.last());
    }
}

#[test]
fn moves_the_cut_to_keep_a_late_tool_result_with_its_call() {
    let context = Context {
        messages: vec![
            user("first task"),
            assistant(vec![call("old", "read", json!({"path": "old.txt"}))]),
            result("old", "read", &"x".repeat(5_000), false),
            assistant(vec![call(
                "crossed",
                "read",
                json!({"path": "crossed.txt"}),
            )]),
            assistant(vec![]),
            result("crossed", "read", "late result", false),
        ],
        ..Context::default()
    };
    let compacted = cliff_compact(&context, None, options(1)).unwrap();
    assert_eq!(compacted.context.messages[2..], context.messages[3..]);
    assert_eq!(compacted.tool_signatures.len(), 1);
    assert_eq!(compacted.tool_signatures[0].id, "old");
}
