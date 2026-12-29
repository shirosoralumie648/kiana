//! A fixed response policy exercises the real request and tool settlement path.
//! This measures the control logic, never a language model's success rate.
use super::*;

#[derive(Default, Debug)]
struct Outcome {
    warnings: usize,
    useless: usize,
    checked: bool,
    recovered: bool,
}
async fn replay(guarded: bool, startup: bool) -> Outcome {
    let record = Arc::new(Mutex::new(Outcome::default()));
    let sink = record.clone();
    let stream = stream_fn_with(move |_, context, _| {
        let mut log = sink.lock().unwrap();
        // The transcript retains earlier user messages; count distinct injected
        // reminders, rather than counting the same reminder on every request.
        let warnings = user_texts(&context)
            .iter()
            .filter(|text| text.contains("cross_parameter_startup_failure"))
            .count();
        let alarm = warnings > log.warnings;
        log.warnings = warnings;
        if log.recovered || log.useless > 6 || (!startup && log.useless == 5) {
            return done_stream(create_assistant_message("done"));
        }
        let cmd = if startup && !log.checked && (alarm || log.useless == 5) {
            "inspect toolchain".to_owned()
        } else {
            format!("test case-{}", log.useless)
        };
        let mut call = tool_call(&format!("call-{}-{}", log.useless, log.checked), "bash");
        call.arguments
            .insert("command".into(), serde_json::json!(cmd));
        done_stream_with_reason(
            create_assistant_tool_use_message(vec![call]),
            DoneReason::ToolUse,
        )
    });
    let events = record.clone();
    let mut tool = agent_tool_with(
        "bash",
        "Simulated command",
        Arc::new(move |_, params, _, _| {
            let events = events.clone();
            Box::pin(async move {
                let mut log = events.lock().unwrap();
                let reply = if params["command"] == "inspect toolchain" {
                    log.checked = true;
                    "fixed the local environment".to_string()
                } else if log.checked {
                    log.recovered = true;
                    "passed".to_string()
                } else {
                    log.useless += 1;
                    if startup {
                        "bash: line 1: cc: command not found\nCommand exited with code 127"
                            .to_string()
                    } else {
                        format!("test failed: assertion {}", log.useless)
                    }
                };
                Ok(AgentToolResult {
                    content: vec![user_text_block(reply)],
                    details: serde_json::json!({}),
                    structured_content: None,
                    usage: None,
                    is_error: Some(!log.checked),
                    terminate: None,
                })
            })
        }),
    );
    tool.parameters = serde_json::json!({"type":"object","properties":{"command":{"type":"string"}},"required":["command"]});
    let config = LoopGuardConfig {
        enabled: guarded,
        ..LoopGuardConfig::default()
    };
    let agent = Agent::new(AgentOptions {
        initial_state: Some(AgentInitialState {
            tools: Some(vec![tool]),
            ..Default::default()
        }),
        loop_guard: Some(Arc::new(Mutex::new(LoopGuard::new(config)))),
        stream_fn: Some(stream),
        ..Default::default()
    })
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), agent.prompt_text("test"))
        .await
        .unwrap()
        .unwrap();
    let mut out = record.lock().unwrap();
    std::mem::take(&mut *out)
}

#[tokio::test]
async fn startup_diagnosis_is_a_one_turn_hint_and_allows_actual_recovery() {
    for guarded in [false, true] {
        let start = std::time::Instant::now();
        let fault = replay(guarded, true).await;
        let control = replay(guarded, false).await;
        eprintln!(
            "guard={guarded} startup={fault:?} assertion={control:?} elapsed={:?}",
            start.elapsed()
        );
        assert!(fault.recovered && fault.checked);
        assert_eq!(fault.warnings, usize::from(guarded));
        assert_eq!(fault.useless, if guarded { 3 } else { 5 });
        assert_eq!(control.useless, 5);
        assert_eq!(control.warnings, 0);
    }
}
