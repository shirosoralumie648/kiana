use super::*;

// The 50k controls use the same seeds, tool responses, and settings as the
// small-window cases. No compaction means there is no compaction-time steering
// synchronization point in the 6800-byte case.
async fn large_window_tool_result(size: usize, model_override: bool) {
    let tool_result = format!("large-tool-result:{}", "x".repeat(size));
    let settings = if model_override {
        json!({"compaction": {"enabled": true, "reserveTokens": 0,
        "keepRecentTokens": 20000, "modelOverrides": {
            "faux/faux-1": {"reserveTokens": 400, "keepRecentTokens": 1750}
        }}})
    } else {
        json!({"compaction": {"enabled": true, "reserveTokens": 400, "keepRecentTokens": 1750}})
    };
    let harness = create_harness(HarnessOptions {
        models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
            id: "faux-1".to_string(),
            context_window: Some(50_000),
            max_tokens: Some(100),
            ..Default::default()
        }]),
        settings: Some(settings_from_json(settings)),
        tools: Some(vec![static_tool(
            "large_result",
            "Returns enough content to cross the compaction threshold",
            tool_result,
            false,
        )]),
        ..Default::default()
    })
    .await;
    let resumed = Arc::new(Mutex::new(String::new()));
    let capture = Arc::clone(&resumed);
    harness.set_responses(vec![
        faux_text_response(format!("old-history:{}", "a".repeat(800))),
        faux_text_response(format!("recent-history:{}", "b".repeat(800))),
        FauxResponseStep::Message(faux_assistant_message(
            faux_tool_call("large_result", IndexMap::new()),
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        )),
        FauxResponseStep::message_factory(move |input| {
            let capture = Arc::clone(&capture);
            async move {
                *capture.lock().unwrap() = common::json_text(&input.context.0.messages).unwrap();
                faux_assistant_message("finished after compaction", Default::default())
            }
        }),
    ]);
    for prompt in [
        "seed old history",
        "seed recent history",
        "run the large tool",
    ] {
        harness
            .session
            .prompt(prompt.to_string(), PromptOptions::default())
            .await
            .unwrap();
    }
    assert!(
        compaction_starts(&harness).is_empty(),
        "timeline={:?}",
        harness.compaction_diagnostics()
    );
    assert!(resumed.lock().unwrap().contains("large-tool-result"));
    assert_eq!(harness.faux.state().call_count(), 4);
    assert_eq!(
        last_assistant_text(&harness).as_deref(),
        Some("finished after compaction")
    );
    harness.cleanup();
}

#[tokio::test]
async fn large_window_oversized_tool_result_without_override() {
    run(large_window_tool_result(8000, false)).await;
}

#[tokio::test]
async fn large_window_oversized_tool_result_with_override() {
    run(large_window_tool_result(8000, true)).await;
}

#[tokio::test]
async fn large_window_steering_fixture_without_compaction() {
    run(large_window_tool_result(6800, false)).await;
}
