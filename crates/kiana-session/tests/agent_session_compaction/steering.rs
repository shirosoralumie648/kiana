use super::*;

/// TS: "includes steering queued during compaction in the resumed assistant request"
#[tokio::test]
async fn includes_steering_queued_during_compaction_in_the_resumed_assistant_request() {
    run(async {
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let armed = Arc::new(AtomicBool::new(false));
        let early_compactions = Arc::new(AtomicUsize::new(0));
        let run_compactions = Arc::new(AtomicUsize::new(0));
        let large_tool = static_tool(
            "large_result",
            "Returns enough content to cross the compaction threshold",
            format!("large-tool-result:{}", "x".repeat(6800)),
            false,
        );
        let harness = create_harness(HarnessOptions {
            models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
                id: "faux-1".to_string(),
                context_window: Some(2600),
                max_tokens: Some(100),
                ..Default::default()
            }]),
            settings: Some(settings_from_json(json!({
                "compaction": { "enabled": true, "reserveTokens": 400, "keepRecentTokens": 1750 }
            }))),
            tools: Some(vec![large_tool]),
            extension_factories: vec![factory({
                let started = Arc::clone(&started);
                let release = Arc::clone(&release);
                let armed = Arc::clone(&armed);
                let early_compactions = Arc::clone(&early_compactions);
                let run_compactions = Arc::clone(&run_compactions);
                move |kiana| {
                    let started = Arc::clone(&started);
                    let release = Arc::clone(&release);
                    let armed = Arc::clone(&armed);
                    let early_compactions = Arc::clone(&early_compactions);
                    let run_compactions = Arc::clone(&run_compactions);
                    let _ = kiana.on(
                        ExtensionEventKind::SessionBeforeCompact,
                        standard(move |event, _ctx| {
                            let started = Arc::clone(&started);
                            let release = Arc::clone(&release);
                            let armed = Arc::clone(&armed);
                            let early_compactions = Arc::clone(&early_compactions);
                            let run_compactions = Arc::clone(&run_compactions);
                            Box::pin(async move {
                                let ExtensionEvent::Session(SessionEvent::BeforeCompact(before)) =
                                    event
                                else {
                                    return Ok(None);
                                };
                                if !armed.load(Ordering::SeqCst) {
                                    early_compactions.fetch_add(1, Ordering::SeqCst);
                                } else if run_compactions.fetch_add(1, Ordering::SeqCst) == 0 {
                                    started.notify_one();
                                    release.notified().await;
                                }
                                Ok(Some(ExtensionEventResult::SessionBeforeCompact(
                                    SessionBeforeCompactResult {
                                        cancel: None,
                                        compaction: Some(CompactionResult {
                                            summary: "compacted history".to_string(),
                                            first_kept_entry_id: before
                                                .preparation
                                                .first_kept_entry_id
                                                .clone(),
                                            tokens_before: before.preparation.tokens_before,
                                            estimated_tokens_after: None,
                                            usage: None,
                                            details: Some(json!({})),
                                        }),
                                    },
                                )))
                            })
                        }),
                    );
                }
            })],
            ..Default::default()
        })
        .await;
        let resumed_request: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let resumed_clone = Arc::clone(&resumed_request);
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
                let resumed = Arc::clone(&resumed_clone);
                async move {
                    *resumed.lock().unwrap() =
                        common::json_text(&input.context.0.messages).unwrap();
                    faux_assistant_message("finished after compaction", Default::default())
                }
            }),
            faux_text_response("finished after delayed steering"),
        ]);

        harness
            .session
            .prompt("seed old history".to_string(), PromptOptions::default())
            .await
            .unwrap();
        harness
            .session
            .prompt("seed recent history".to_string(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(
            early_compactions.load(Ordering::SeqCst),
            0,
            "unexpected compaction while seeding history"
        );
        armed.store(true, Ordering::SeqCst);
        let prompt_session = harness.session.clone();
        let mut prompt = tokio::task::spawn_local(async move {
            prompt_session
                .prompt("run the large tool".to_string(), PromptOptions::default())
                .await
        });
        tokio::select! {
            _ = started.notified() => {}
            result = &mut prompt => panic!("prompt ended before compaction started: {result:?}"),
        }
        harness
            .session
            .steer("change direction".to_string(), None, None)
            .await
            .unwrap();
        assert!(
            harness
                .session
                .active_user_requirements()
                .iter()
                .all(|entry| entry.text != "change direction"),
            "pending steering must stay out of the requirements during compaction"
        );
        release.notify_one();
        prompt.await.unwrap().unwrap();

        assert_eq!(
            run_compactions.load(Ordering::SeqCst),
            1,
            "expected exactly one threshold compaction; timeline={:?}",
            harness.compaction_diagnostics()
        );
        assert_eq!(
            compaction_starts(&harness),
            vec![CompactionReason::Threshold]
        );
        let request = resumed_request.lock().unwrap();
        assert_eq!(
            request.matches("change direction").count(),
            1,
            "resumed request must contain the steering once"
        );
        assert_eq!(
            harness
                .session
                .active_user_requirements()
                .iter()
                .filter(|entry| entry.text == "change direction")
                .count(),
            1,
            "steering must enter the requirement list once"
        );
        assert_eq!(harness.faux.state().call_count(), 4);
        harness.cleanup();
    })
    .await;
}
