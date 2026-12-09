use indexmap::IndexMap;
use kiana_ext_api::events::{
    BeforeAgentStartEventResult, BeforeAgentStartEventResultWithPatch, ExtensionEventResult,
    ToolCallEventResult, ToolCallEventResultWithPatch,
};
use kiana_ext_api::system_prompt::{ContextFile, NormalizedBuildSystemPromptOptions};
use serde_json::json;

#[test]
fn tool_call_patch_preserves_the_legacy_result_and_wire_shape() {
    let legacy = ToolCallEventResult {
        block: Some(false),
        reason: Some("reviewed".to_owned()),
        terminate: Some(true),
    };
    let _legacy_handler_result = ExtensionEventResult::ToolCall(legacy.clone());
    let wire = json!({ "block": false, "reason": "reviewed", "terminate": true });
    let unpatched: ToolCallEventResultWithPatch =
        serde_json::from_value(wire.clone()).expect("legacy result parses");
    assert_eq!(unpatched.result, legacy);
    assert_eq!(unpatched.updated_input, None);
    assert_eq!(serde_json::to_value(unpatched).unwrap(), wire);
    assert_eq!(
        serde_json::to_value(ToolCallEventResultWithPatch::default()).unwrap(),
        json!({})
    );

    let patched = legacy.with_updated_input(IndexMap::new());
    let wire = serde_json::to_value(&patched).unwrap();
    assert_eq!(
        wire,
        json!({ "block": false, "reason": "reviewed", "terminate": true, "updatedInput": {} })
    );
    assert_eq!(
        serde_json::from_value::<ToolCallEventResultWithPatch>(wire).unwrap(),
        patched
    );
    assert!(
        serde_json::from_value::<ToolCallEventResultWithPatch>(
            json!({ "updatedInput": "invalid" })
        )
        .is_err()
    );
}

#[test]
fn agent_start_patch_preserves_legacy_section_deletions() {
    let legacy = BeforeAgentStartEventResult {
        message: None,
        system_prompt: Some("prompt".to_owned()),
        system_prompt_sections: Some(IndexMap::from([("removed".to_owned(), None)])),
    };
    let _legacy_handler_result = ExtensionEventResult::BeforeAgentStart(legacy.clone());
    let wire = json!({ "systemPrompt": "prompt", "systemPromptSections": { "removed": null } });
    let unpatched: BeforeAgentStartEventResultWithPatch =
        serde_json::from_value(wire.clone()).expect("legacy result parses");
    assert_eq!(unpatched.result, legacy);
    assert_eq!(unpatched.system_prompt_options, None);
    assert_eq!(serde_json::to_value(unpatched).unwrap(), wire);
    assert_eq!(
        serde_json::to_value(BeforeAgentStartEventResultWithPatch::default()).unwrap(),
        json!({})
    );

    let patched = legacy.with_system_prompt_options(NormalizedBuildSystemPromptOptions {
        selected_tools: vec!["read".to_owned()],
        hidden_tools: vec!["write".to_owned()],
        prompt_guidelines: vec!["Read first".to_owned()],
        context_files: vec![ContextFile {
            path: "AGENTS.md".to_owned(),
            content: "Instructions".to_owned(),
        }],
        ..Default::default()
    });
    let wire = serde_json::to_value(&patched).unwrap();
    assert_eq!(wire["systemPromptSections"], json!({ "removed": null }));
    assert_eq!(
        wire["systemPromptOptions"]["selectedTools"],
        json!(["read"])
    );
    assert_eq!(wire["systemPromptOptions"]["hiddenTools"], json!(["write"]));
    assert_eq!(
        wire["systemPromptOptions"]["promptGuidelines"],
        json!(["Read first"])
    );
    assert_eq!(
        wire["systemPromptOptions"]["contextFiles"][0]["path"],
        "AGENTS.md"
    );
    assert_eq!(
        serde_json::from_value::<BeforeAgentStartEventResultWithPatch>(wire).unwrap(),
        patched
    );
}
