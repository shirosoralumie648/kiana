//! Exercise both sides of the finish → prepare handoff through a real tool round.
use super::*;

fn tool_round() -> Agent {
    let calls = AtomicUsize::new(0);
    Agent::new(AgentOptions {
        initial_state: Some(AgentInitialState {
            tools: Some(vec![noop_tool()]),
            ..Default::default()
        }),
        stream_fn: Some(stream_fn_with(move |_, _, _| {
            match calls.fetch_add(1, Ordering::SeqCst) {
                0 => done_stream_with_reason(
                    create_assistant_tool_use_message(vec![tool_call("tool-1", "noop")]),
                    DoneReason::ToolUse,
                ),
                1 => done_stream(create_assistant_message("done")),
                _ => panic!("unexpected third request"),
            }
        })),
        ..Default::default()
    })
    .unwrap()
}

fn buffers(turn: &AgentTurnContext) -> (usize, usize) {
    assert!(!turn.context.messages.is_empty());
    assert!(!turn.new_messages.is_empty());
    (
        turn.context.messages.as_ptr() as usize,
        turn.new_messages.as_ptr() as usize,
    )
}

#[tokio::test]
async fn preparation_reuses_the_unretained_turn_snapshot() {
    let agent = tool_round();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let finish = observed.clone();
    agent.set_shared_finish_turn(Some(Arc::new(move |turn, signal| {
        assert!(!signal.unwrap().is_cancelled());
        if !turn.tool_results.is_empty() {
            finish.lock().unwrap().push(buffers(&turn));
        }
        Box::pin(async { None })
    })));
    // Match the structured-output and session wrappers installed by AgentSession.
    let previous = agent.shared_finish_turn().unwrap();
    agent.set_shared_finish_turn(Some(Arc::new(move |turn, signal| previous(turn, signal))));
    let prepare = observed.clone();
    agent.set_prepare_next_turn_with_context(Some(Arc::new(move |turn, _| {
        prepare.lock().unwrap().push(buffers(&turn));
        Box::pin(async { None })
    })));
    agent.prompt_text("start").await.unwrap();
    let observed = observed.lock().unwrap();
    assert_eq!(observed.len(), 2);
    assert_eq!(
        observed[0], observed[1],
        "turn history was copied before preparation"
    );
}

#[tokio::test]
async fn retained_finish_turn_stays_independent_of_preparation() {
    let agent = tool_round();
    let retained = Arc::new(Mutex::new(None));
    let finish = retained.clone();
    agent.set_shared_finish_turn(Some(Arc::new(move |turn, _| {
        if !turn.tool_results.is_empty() {
            *finish.lock().unwrap() = Some(turn);
        }
        Box::pin(async { None })
    })));
    let prepare = retained.clone();
    let prepared = Arc::new(AtomicBool::new(false));
    let done = prepared.clone();
    agent.set_prepare_next_turn_with_context(Some(Arc::new(move |mut turn, _| {
        let saved = prepare.lock().unwrap();
        let original = saved.as_ref().unwrap();
        assert_ne!(buffers(original), buffers(&turn));
        turn.context.messages.clear();
        turn.new_messages.clear();
        done.store(true, Ordering::SeqCst);
        Box::pin(async { None })
    })));
    agent.prompt_text("start").await.unwrap();
    assert!(prepared.load(Ordering::SeqCst));
    let saved = retained.lock().unwrap();
    let turn = saved.as_ref().unwrap();
    assert_eq!(turn.tool_results.len(), 1);
    assert_eq!(turn.context.messages.last().unwrap().role(), "toolResult");
    assert_eq!(turn.new_messages.last().unwrap().role(), "toolResult");
}

#[tokio::test]
async fn owned_finish_can_wrap_and_replace_a_shared_hook() {
    let agent = tool_round();
    let calls = Arc::new(AtomicUsize::new(0));
    let hook_calls = calls.clone();
    agent.set_shared_finish_turn(Some(Arc::new(move |turn, signal| {
        assert!(signal.is_some());
        assert!(turn.context.messages.is_empty());
        assert!(turn.new_messages.is_empty());
        hook_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { None })
    })));
    let prior = agent.finish_turn().unwrap();
    agent.set_finish_turn(Some(Arc::new(move |mut turn, signal| {
        turn.context.messages.clear();
        turn.new_messages.clear();
        prior(turn, signal)
    })));
    let prepared = Arc::new(AtomicBool::new(false));
    let done = prepared.clone();
    agent.set_prepare_next_turn_with_context(Some(Arc::new(move |turn, _| {
        assert_eq!(turn.context.messages.last().unwrap().role(), "toolResult");
        assert_eq!(turn.new_messages.last().unwrap().role(), "toolResult");
        done.store(true, Ordering::SeqCst);
        Box::pin(async { None })
    })));
    agent.prompt_text("start").await.unwrap();
    assert!(prepared.load(Ordering::SeqCst));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    agent.set_finish_turn(None);
    assert!(agent.finish_turn().is_none());
}

/// Observe the actual inputs rather than timing allocation or relying on pointer reuse.
#[tokio::test]
async fn session_hooks_omit_only_the_requested_history_and_restore_each_replacement() {
    for (prepare_full, before_full, after_full) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, true, true),
    ] {
        let agent = tool_round();
        let observations = Arc::new(Mutex::new(Vec::new()));
        let observed = observations.clone();
        let record = move |which, context: kiana_agent_core::AgentContext| {
            let full = context
                .messages
                .iter()
                .any(|m| user_message_contains(m, "start"))
                && context
                    .tools
                    .as_ref()
                    .is_some_and(|tools| tools.iter().any(|t| t.name == "noop"));
            let empty = context.messages.is_empty() && context.tools.is_none();
            observed.lock().unwrap().push((which, full, empty));
        };
        let before = record.clone();
        let after = record.clone();
        agent.set_context_free_session_hooks(
            Some(Arc::new(move |call, signal| {
                assert_eq!(call.tool_call.id, "tool-1");
                assert!(!signal.unwrap().is_cancelled());
                before("before", call.context);
                Box::pin(async { None })
            })),
            Some(Arc::new(move |call, signal| {
                assert_eq!(call.tool_call.id, "tool-1");
                assert!(!call.is_error);
                assert!(!signal.unwrap().is_cancelled());
                after("after", call.context);
                Box::pin(async { None })
            })),
            Arc::new(move |request, signal| {
                assert!(!signal.unwrap().is_cancelled());
                record("prepare", request.context);
                Box::pin(async { None })
            }),
        );
        if prepare_full {
            agent.set_prepare_request(agent.prepare_request());
        }
        if before_full {
            agent.set_before_tool_call(agent.before_tool_call());
        }
        if after_full {
            agent.set_after_tool_call(agent.after_tool_call());
        }
        // Match the session installing a background reminder after its hooks.
        agent.on_prepared_context(|_| panic!("no update returned"));
        agent.prompt_text("start").await.unwrap();
        assert_eq!(
            observations.lock().unwrap().as_slice(),
            [
                ("prepare", prepare_full, !prepare_full),
                ("before", before_full, !before_full),
                ("after", after_full, !after_full),
                ("prepare", prepare_full, !prepare_full),
            ]
        );
    }
}

#[tokio::test]
async fn prepared_context_only_appends_to_live_successful_updates() {
    use kiana_agent_core::types::{AgentRequestUpdate, PrepareRequestContext};

    let agent = tool_round();
    agent.set_prepare_request(Some(Arc::new(|request, _| {
        Box::pin(async move {
            Some(AgentRequestUpdate {
                context: Some(request.context),
                ..Default::default()
            })
        })
    })));
    agent.on_prepared_context(|context| context.messages.push(create_user_message("reminder")));
    let prepare = agent.prepare_request().unwrap();
    for (cancelled, expected_len) in [(true, 1), (false, 2)] {
        let signal = tokio_util::sync::CancellationToken::new();
        if cancelled {
            signal.cancel();
        }
        let request = PrepareRequestContext {
            context: kiana_agent_core::AgentContext {
                messages: vec![create_user_message("original")],
                tools: None,
            },
            model: agent.model(),
            thinking_level: agent.thinking_level(),
        };
        let update = prepare(request, Some(signal)).await.unwrap();
        let messages = update.context.unwrap().messages;
        assert_eq!(messages.len(), expected_len);
        assert!(user_message_contains(&messages[0], "original"));
        if !cancelled {
            assert!(user_message_contains(&messages[1], "reminder"));
        }
    }
}

#[test]
fn unchanged_declarations_require_exact_unique_schemas_and_no_other_deltas() {
    use kiana_agent_core::agent_loop::tool_declarations_match;
    use kiana_agent_core::types::AgentContext;

    let mut tool = noop_tool();
    tool.parameters = serde_json::json!({"type":"object", "properties":{}});
    let mut declaration = tool_declaration(&tool.name);
    declaration.description.clone_from(&tool.description);
    declaration.parameters.clone_from(&tool.parameters);
    let declaring = |tools| {
        let mut message = system_message("instructions", 1);
        let AgentMessage::Standard(Message::System(system)) = &mut message else {
            unreachable!()
        };
        system.tools_added = Some(tools);
        message
    };
    let mut context = AgentContext {
        messages: vec![
            declaring(vec![declaration.clone()]),
            create_user_message("task"),
        ],
        tools: Some(vec![tool.clone()]),
    };
    assert!(tool_declarations_match(
        &context,
        &[system_message("note", 2)]
    ));
    let custom = custom_system_message("", None, Some(vec![declaration.clone()]), None, 3);
    assert!(!tool_declarations_match(&context, &[custom]));
    assert!(!tool_declarations_match(
        &context,
        &[declaring(vec![declaration.clone()])]
    ));
    let mut removed = system_message("", 4);
    if let AgentMessage::Standard(Message::System(system)) = &mut removed {
        system.tools_removed = Some(vec![ToolReference {
            name: tool.name.clone(),
        }]);
    }
    assert!(!tool_declarations_match(&context, &[removed]));
    context.tools.as_mut().expect("declared tools")[0].parameters =
        serde_json::json!({"properties":{}, "type":"object"});
    assert!(!tool_declarations_match(&context, &[]));
    context.messages = vec![declaring(vec![declaration.clone(), declaration])];
    context.tools = Some(vec![tool.clone(), tool]);
    assert!(!tool_declarations_match(&context, &[]));
}

#[tokio::test]
async fn session_turns_omit_history_and_restore_it_for_mid_run_replacement() {
    for replace in [false, true] {
        let agent = tool_round();
        let prepared = Arc::new(AtomicUsize::new(0));
        let changed = prepared.clone();
        let original = prepared.clone();
        let weak = agent.downgrade();
        agent.set_context_free_turn_hooks(
            Arc::new(move |turn, signal| {
                assert!(!signal.expect("run signal").is_cancelled());
                assert!(turn.context.messages.is_empty() && turn.context.tools.is_none());
                assert!(turn.new_messages.is_empty());
                if replace && !turn.tool_results.is_empty() {
                    let called = changed.clone();
                    let agent = weak.upgrade().expect("running agent");
                    agent.steer(create_user_message("queued for next turn"));
                    agent.set_prepare_next_turn_with_context(Some(Arc::new(
                        move |turn, signal| {
                            assert!(!signal.expect("same run").is_cancelled());
                            assert_eq!(turn.tool_results.len(), 1);
                            assert_eq!(
                                turn.context.tools.as_deref().expect("tools")[0].name,
                                "noop"
                            );
                            for messages in [&turn.context.messages, &turn.new_messages] {
                                assert_eq!(messages.last().expect("result").role(), "toolResult");
                                assert!(messages.iter().any(|m| m.role() == "user"));
                            }
                            called.fetch_add(1, Ordering::SeqCst);
                            Box::pin(async { None })
                        },
                    )));
                }
                Box::pin(async { None })
            }),
            Arc::new(move |turn, _| {
                assert!(!replace);
                assert!(turn.context.messages.is_empty() && turn.new_messages.is_empty());
                assert_eq!(turn.tool_results.len(), 1);
                original.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { None })
            }),
        );
        agent.set_context_free_session_hooks(None, None, Arc::new(|_, _| Box::pin(async { None })));
        agent.prompt_text("start").await.expect("tool round");
        assert_eq!(
            agent
                .messages()
                .iter()
                .filter(|message| user_message_contains(message, "queued for next turn"))
                .count(),
            usize::from(replace),
        );
        assert_eq!(prepared.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn ordinary_finish_setters_restore_history_after_builtin_turn_hooks() {
    for shared in [false, true] {
        let agent = tool_round();
        agent.set_context_free_turn_hooks(
            Arc::new(|_, _| panic!("finish hook was replaced")),
            Arc::new(|_, _| Box::pin(async { None })),
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let check = move |turn: &AgentTurnContext| {
            buffers(turn);
            count.fetch_add(1, Ordering::SeqCst);
        };
        if shared {
            agent.set_shared_finish_turn(Some(Arc::new(move |turn, _| {
                check(&turn);
                Box::pin(async { None })
            })));
        } else {
            agent.set_finish_turn(Some(Arc::new(move |turn, _| {
                check(&turn);
                Box::pin(async { None })
            })));
        }
        agent.prompt_text("start").await.expect("tool round");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

#[tokio::test]
async fn self_replacing_prepare_hooks_keep_their_resources_until_completion() {
    for legacy in [false, true] {
        let agent = tool_round();
        let weak = agent.downgrade();
        let resource = Arc::new(());
        let observed = Arc::downgrade(&resource);
        let completed = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&completed);
        let clear = move || {
            let alive = Arc::downgrade(&resource);
            let done = Arc::clone(&done);
            let agent = weak.upgrade().expect("running agent");
            agent.set_prepare_next_turn_with_context(None);
            agent.set_prepare_next_turn(None);
            async move {
                tokio::task::yield_now().await;
                assert!(alive.upgrade().is_some());
                done.store(true, Ordering::SeqCst);
                None
            }
        };
        if legacy {
            agent.set_prepare_next_turn(Some(Arc::new(move |_| Box::pin(clear()))));
        } else {
            agent.set_prepare_next_turn_with_context(Some(Arc::new(move |_, _| Box::pin(clear()))));
        }
        agent.prompt_text("start").await.expect("tool round");
        assert!(completed.load(Ordering::SeqCst));
        assert!(observed.upgrade().is_none());
    }
}
