//! 回调内请求取消时，监听任务运行前也不能再发出调用和回复。

use super::*;

/// 单线程下工具取消执行后可立即返回，监听任务要等当前任务让出才会运行。
/// 此期间既不能用普通回复恢复脚本，也不能调度队列里的下一次调用。
#[tokio::test(flavor = "current_thread")]
async fn cancellation_by_a_tool_suppresses_its_reply_and_queued_calls() {
    let launcher = FakeLauncher::new();
    let base = base_with(&launcher, defaults());
    let token = CancellationToken::new();
    let stop = token.clone();
    base.register_tool(CodemodeTool::new(
        "stop",
        Arc::new(move |_, _| {
            stop.cancel();
            Box::pin(async { Ok(Value::Null) })
        }),
    ))
    .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    base.register_tool(record_tool("next", Arc::clone(&seen)))
        .unwrap();
    base.set_tool_call_limits(CodemodeToolCallLimits {
        max_concurrent_calls: 1,
        max_total_calls: 2,
    });
    let result = base.execute(
        "",
        CodemodeExecuteOptions {
            signal: Some(token),
            ..execute_options()
        },
    );
    let events = launcher.events().await;
    for (id, name) in [(1, "stop"), (2, "next")] {
        events.message(json!({"type":"call","id":id,"target":"tool","name":name,"args":"null"}));
    }
    let result = tokio::time::timeout(Duration::from_secs(5), result)
        .await
        .expect("abort must settle")
        .expect("not closed");
    assert_eq!(
        error_of(&result).kind,
        kiana_codemode::CodemodeErrorKind::Aborted
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "queued tool ran after cancellation"
    );
    assert!(
        launcher.channel.sent().is_empty(),
        "a reply resumed the aborted script"
    );
    assert_eq!(launcher.channel.stops.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_from_a_live_observer_stops_at_the_observed_boundary() {
    use kiana_codemode::runtime::execution::CodemodeEvent;

    for stop_at_start in [true, false] {
        let launcher = FakeLauncher::new();
        let base = base_with(&launcher, defaults());
        let seen = Arc::new(Mutex::new(Vec::new()));
        base.register_tool(record_tool("step", Arc::clone(&seen)))
            .unwrap();
        let stop = CancellationToken::new();
        let result = base.execute_with_events(
            "",
            CodemodeExecuteOptions {
                signal: Some(stop.clone()),
                ..execute_options()
            },
            Arc::new(move |event| match event {
                CodemodeEvent::ToolCallStart { .. } if stop_at_start => stop.cancel(),
                CodemodeEvent::ToolCallFinish { .. } if !stop_at_start => stop.cancel(),
                _ => {}
            }),
        );
        let events = launcher.events().await;
        events.message(json!({"type":"call","id":1,"target":"tool","name":"step","args":"1"}));
        let result = tokio::time::timeout(Duration::from_secs(5), result)
            .await
            .expect("abort must settle")
            .expect("not closed");
        assert_eq!(
            error_of(&result).kind,
            kiana_codemode::CodemodeErrorKind::Aborted
        );
        assert_eq!(seen.lock().unwrap().len(), usize::from(!stop_at_start));
        assert!(launcher.channel.sent().is_empty());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_stops_deterministic_delivery_before_the_listener_runs() {
    let launcher = FakeLauncher::new();
    let base = base_with(&launcher, defaults());
    let token = CancellationToken::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::clone(&seen);
    let run = base
        .start(
            "",
            CodemodeRunOptions {
                signal: Some(token.clone()),
                on_call: Some(Arc::new(move |call| calls.lock().unwrap().push(call.id))),
                ..run_options()
            },
        )
        .unwrap();
    let events = launcher.events().await;
    events.message(json!({"type":"call","id":1,"target":"tool","name":"step","args":"1"}));
    token.cancel();
    events.message(json!({"type":"call","id":2,"target":"tool","name":"step","args":"2"}));
    run.deliver(
        1.0,
        0.0,
        1,
        CodemodeOutcome::Ok(CodemodeOutcomeOk {
            ok: true,
            value: None,
        }),
    )
    .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), run.result)
        .await
        .expect("abort must settle");
    assert_eq!(
        error_of(&result).kind,
        kiana_codemode::CodemodeErrorKind::Aborted
    );
    assert_eq!(*seen.lock().unwrap(), vec![1]);
    assert!(launcher.channel.sent().is_empty());
}
