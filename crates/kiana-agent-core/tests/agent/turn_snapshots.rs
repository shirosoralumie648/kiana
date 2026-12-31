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
