#![cfg(unix)]

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use kiana_sdk::{
    BoxFuture, CancellationToken, ControlResponse, KianaClient, KianaOptions, KianaSession,
    PermissionError, PermissionHandler, PermissionPromptOutcome, PermissionPromptOutcomeExt,
    PermissionPromptRequest, ProtocolEvent, Query, QueryOptions, ResultObject, SdkError,
    StreamEvent, StreamEventExt, TypedProtocolEvent,
};
use serde_json::json;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

const TEST_TIMEOUT: Duration = Duration::from_secs(3);

fn options(mode: &str) -> KianaOptions {
    KianaOptions {
        executable: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-kiana.sh"),
        extra_args: vec![mode.into()],
        ..KianaOptions::default()
    }
}

async fn connect(mode: &str) -> KianaSession {
    KianaClient::connect(options(mode)).await.unwrap()
}

async fn event(query: &mut Query) -> ProtocolEvent {
    timeout(TEST_TIMEOUT, query.next_event())
        .await
        .expect("Event timed out")
        .expect("Event stream ended")
        .expect("Event failed")
}

async fn typed_event(query: &mut Query) -> TypedProtocolEvent {
    timeout(TEST_TIMEOUT, query.next_typed_event())
        .await
        .expect("Typed event timed out")
        .expect("Typed event stream ended")
        .expect("Typed event failed")
}

async fn result(query: &mut Query) -> ResultObject {
    timeout(TEST_TIMEOUT, query.result())
        .await
        .expect("Query timed out")
        .expect("Query failed")
}

async fn pid(query: &mut Query) -> i32 {
    let ProtocolEvent::Header(header) = event(query).await else {
        panic!("Expected session header");
    };
    assert_eq!(header["id"], "fixture");
    i32::try_from(header["pid"].as_i64().unwrap()).unwrap()
}

async fn waiting_query(session: &KianaSession, prompt: &str) -> (Query, i32) {
    let mut query = session.query(prompt).await.unwrap();
    let pid = pid(&mut query).await;
    assert_eq!(
        event(&mut query).await,
        ProtocolEvent::Event(json!({"type": "assistant", "message": "waiting"}))
    );
    (query, pid)
}

async fn assert_reaped(pid: i32) {
    timeout(TEST_TIMEOUT, async {
        loop {
            // SAFETY: 信号 0 只检查 fixture 的 PID，僵尸进程仍会通过此检查。
            if unsafe { libc::kill(pid, 0) } == -1 {
                assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Child was not reaped");
}

async fn close(session: KianaSession) -> Result<(), SdkError> {
    timeout(TEST_TIMEOUT, session.close())
        .await
        .expect("Close timed out")
}

async fn interrupt(session: &KianaSession) {
    timeout(TEST_TIMEOUT, session.interrupt())
        .await
        .expect("Interrupt timed out")
        .expect("Interrupt failed");
}

#[tokio::test]
async fn sdk_query_events_errors() {
    let cwd = tempfile::tempdir().unwrap();
    std::fs::write(cwd.path().join("cwd-marker"), "").unwrap();
    let session = KianaClient::connect(KianaOptions {
        cwd: Some(cwd.path().into()),
        env: vec![("KIANA_SDK_TEST_VALUE".into(), "fixture env".into())],
        model: Some("fixture model".into()),
        ..options("basic")
    })
    .await
    .unwrap();
    let mut query = session.query("hi\n\"世界\"").await.unwrap();
    let child_pid = pid(&mut query).await;
    assert_eq!(
        event(&mut query).await,
        ProtocolEvent::Event(json!({"type": "assistant", "message": "你好"}))
    );
    let ProtocolEvent::Result(result) = event(&mut query).await else {
        panic!("Expected query result");
    };
    assert_eq!(result.result, "hello");
    assert_eq!(query.result().await.unwrap(), result);
    assert!(query.next_event().await.is_none());
    close(session).await.unwrap();
    assert_reaped(child_pid).await;

    let session = connect("error").await;
    let mut query = session.query("fail").await.unwrap();
    let child_pid = pid(&mut query).await;
    assert!(matches!(
        timeout(TEST_TIMEOUT, query.result()).await.unwrap(),
        Err(SdkError::Exit { code: Some(23), stderr }) if stderr == "child failed\nsecond line\n"
    ));
    assert_reaped(child_pid).await;
    assert!(matches!(
        close(session).await,
        Err(SdkError::Exit { code: Some(23), .. })
    ));

    let missing_path = cwd.path().join("missing-kiana");
    let error = KianaClient::connect(KianaOptions {
        executable: missing_path.clone(),
        ..KianaOptions::default()
    })
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        SdkError::BinaryNotFound { executable, source }
            if executable == missing_path && source.kind() == io::ErrorKind::NotFound
    ));
}

#[tokio::test]
async fn connect_exposes_startup_crashes_immediately_with_stderr_and_session_id() {
    let auth_error = KianaClient::connect(options("startup_auth_crash"))
        .await
        .unwrap_err();
    assert!(matches!(
        auth_error,
        SdkError::AuthRequired { ref detail, .. }
            if detail.contains("No models available") && detail.contains("ANTHROPIC_API_KEY")
    ));
    assert_eq!(
        auth_error.ci_exit_code(),
        Some(kiana_sdk::CiExitCode::AuthError)
    );

    let exit_error = KianaClient::connect(options("startup_exit_crash"))
        .await
        .unwrap_err();
    assert!(matches!(
        exit_error,
        SdkError::Exit { code: Some(42), ref stderr } if stderr.contains("fatal boot error")
    ));

    let captured = Arc::new(Mutex::new(Vec::new()));
    let sink = captured.clone();
    let opts = options("prompt_stderr").on_stderr_line(move |line| {
        sink.lock().unwrap().push(line.to_owned());
    });
    let session = KianaClient::connect(opts).await.unwrap();
    // session_id is available right after connect(), before the first prompt.
    assert_eq!(session.session_id().as_deref(), Some("fixture"));
    let answer = session.prompt("stream text").await.unwrap();
    assert_eq!(answer.text, "Final answer.");
    close(session).await.unwrap();
    assert!(
        captured
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("warning before result"))
    );
}

#[tokio::test]
async fn dropped_query_does_not_consume_the_next_turn() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("dropped_query").await;
        let mut first = session.query("first").await.unwrap();
        let child_pid = pid(&mut first).await;
        std::thread::spawn(move || drop(first)).join().unwrap();

        let mut query = session.query("second").await.unwrap();
        let ProtocolEvent::Result(result) = event(&mut query).await else {
            panic!("the second turn received an event from the dropped turn");
        };
        assert_eq!(result.result, "second result");
        close(session).await.unwrap();
        assert_reaped(child_pid).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn timed_out_query_interrupts_even_when_the_handle_is_retained() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("timed_out_query").await;
        let mut first = session.query("first").await.unwrap();
        let child_pid = pid(&mut first).await;
        assert!(matches!(
            first.result_with_timeout(Duration::from_millis(25)).await,
            Err(SdkError::Timeout)
        ));
        let mut second = session.query("second").await.unwrap();
        let ProtocolEvent::Result(result) = event(&mut second).await else {
            panic!("the second turn received the cancelled turn's interrupt acknowledgement");
        };
        assert_eq!(result.result, "second result");
        drop(first);
        close(session).await.unwrap();
        assert_reaped(child_pid).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn typed_stream_wakes_when_the_query_token_is_cancelled() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("timed_out_query").await;
        let cancel = CancellationToken::new();
        let mut first = session
            .query_with_options("first", QueryOptions::new().cancel(cancel.clone()))
            .await
            .unwrap();
        let child_pid = pid(&mut first).await;
        let (event, ()) = tokio::join!(first.next(), async {
            tokio::task::yield_now().await;
            cancel.cancel();
        });
        assert!(matches!(event, Some(Err(SdkError::Cancelled))));
        assert!(first.next().await.is_none());

        let mut second = session.query("second").await.unwrap();
        assert_eq!(second.result().await.unwrap().result, "second result");
        close(session).await.unwrap();
        assert_reaped(child_pid).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn acknowledged_interrupt_without_turn_completion_reaps_the_child() {
    timeout(TEST_TIMEOUT, async {
        let session = KianaClient::connect(KianaOptions {
            graceful_shutdown_timeout: Duration::from_millis(200),
            termination_timeout: Duration::from_millis(200),
            ..options("ignored_interrupt")
        })
        .await
        .unwrap();
        let mut query = session.query("never finishes").await.unwrap();
        let child_pid = pid(&mut query).await;
        drop(query);

        // The cancellation must run while the session handle is still retained.
        assert_reaped(child_pid).await;
        let error = session.close().await.unwrap_err();
        assert!(matches!(error, SdkError::Exit { stderr, .. }
            if stderr.contains("interrupt received without turn completion\n")));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn sdk_reads_typed_events_and_preserves_future_events() {
    let session = connect("interrupt").await;
    let mut query = session.query("interrupt me").await.unwrap();
    assert!(matches!(
        typed_event(&mut query).await,
        TypedProtocolEvent::Stream(StreamEvent::SessionHeader { id, .. }) if id == "fixture"
    ));
    assert_eq!(
        typed_event(&mut query).await,
        TypedProtocolEvent::Stream(StreamEvent::Unknown {
            event_type: "assistant".into(),
            raw: json!({"type": "assistant", "message": "waiting"}),
        })
    );
    interrupt(&session).await;
    assert!(matches!(
        typed_event(&mut query).await,
        TypedProtocolEvent::ControlResponse(ControlResponse::Success { request_id, .. })
            if request_id == "unmatched"
    ));
    let TypedProtocolEvent::Result(terminal) = typed_event(&mut query).await else {
        panic!("Expected typed result");
    };
    assert_eq!(terminal.result, "interrupt acknowledged");
    assert_eq!(result(&mut query).await, terminal);
    assert!(query.next_typed_event().await.is_none());
    close(session).await.unwrap();
}

#[tokio::test]
async fn sdk_query_bounded_event_channel_backpressures_flooding_child() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("flood-done");
    let session = KianaClient::connect(KianaOptions {
        env: vec![(
            "KIANA_SDK_FLOOD_MARKER".into(),
            marker.to_string_lossy().into_owned(),
        )],
        ..options("flood")
    })
    .await
    .unwrap();
    let mut query = session.query("flood").await.unwrap();
    let child_pid = pid(&mut query).await;

    // 暂停消费 Query 事件：有界事件通道（容量 64）填满后 read_stdout 停止读取，
    // OS 管道再填满，子进程应阻塞在写 stdout，还没写完 marker。
    sleep(Duration::from_millis(200)).await;
    assert!(
        !marker.exists(),
        "child should be blocked writing stdout while events are unconsumed"
    );
    // SAFETY: 信号 0 只检查 fixture 的 PID 是否仍存在。
    assert_eq!(
        unsafe { libc::kill(child_pid, 0) },
        0,
        "child should still be alive"
    );

    // 恢复消费后所有事件按序到达，子进程完成并写出 marker 与 result。
    let mut deltas = 0usize;
    loop {
        match event(&mut query).await {
            ProtocolEvent::Event(value) if value["type"] == "text_delta" => {
                assert_eq!(value["delta"].as_str().unwrap().len(), 100);
                deltas += 1;
            }
            ProtocolEvent::Result(result) => {
                assert_eq!(result.result, "flooded");
                break;
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
    assert_eq!(deltas, 4000);
    assert!(
        marker.exists(),
        "child should finish after consumer resumes"
    );
    close(session).await.unwrap();
    assert_reaped(child_pid).await;
}

#[tokio::test]
async fn sdk_stream_extracts_text_deltas_from_both_wire_formats() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("delta_stream").await;
        let mut query = session.query("stream text").await.unwrap();
        assert!(matches!(
            query.next().await.unwrap().unwrap(),
            TypedProtocolEvent::Stream(StreamEvent::SessionHeader { .. })
        ));
        let top = typed_event(&mut query).await;
        assert_eq!(top.text_delta(), Some("Hello, "));
        let TypedProtocolEvent::Stream(top_stream) = top else {
            panic!("expected the top-level text event");
        };
        assert_eq!(top_stream.text_delta(), Some("Hello, "));
        assert_eq!(query.next_text_delta().await.unwrap().unwrap(), "世界!");
        assert!(query.next_text_delta().await.is_none());
        assert_eq!(
            result(&mut query).await.structured_output,
            Some(json!({"ok":true}))
        );
        close(session).await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn sdk_prompt_collects_deltas_when_the_result_has_no_text() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("delta_stream").await;
        let answer = session.prompt("stream text").await.unwrap();
        assert_eq!(answer.text, "Hello, 世界!");
        assert!(answer.result.result.is_empty());
        assert_eq!(answer.result.usage.total_tokens, 3);
        assert!(
            session
                .close_with_diagnostics()
                .await
                .unwrap()
                .stderr
                .is_empty()
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn sdk_one_shot_prompt_keeps_successful_stderr_through_shutdown() {
    let answer = timeout(
        TEST_TIMEOUT,
        KianaClient::prompt(options("prompt_stderr"), "stream text"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(answer.text, "Final answer.");
    assert_eq!(answer.result.structured_output, Some(json!({"ok":true})));
    assert!(answer.diagnostics.stderr.starts_with("[stderr truncated]"));
    assert!(
        answer
            .diagnostics
            .stderr
            .ends_with("warning before result\nwarning after end_session\n")
    );
    assert!(answer.diagnostics.stderr.len() < 66_000);
}

#[tokio::test]
async fn sdk_protocol_close_error_keeps_stderr_from_an_exit_zero_child() {
    let error = timeout(
        TEST_TIMEOUT,
        KianaClient::prompt(options("clean_without_ack_warning"), "finish"),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(matches!(
        error,
        SdkError::Protocol(message)
            if message.starts_with("Kiana exited before acknowledging end_session")
                && message.contains("warning while closing without acknowledgement")
    ));
}

#[tokio::test]
async fn stderr_tail_preserves_the_end_and_reports_truncation() {
    let session = connect("stderr_tail").await;
    let mut query = session.query("fail").await.unwrap();
    let Err(SdkError::Exit { stderr, .. }) = query.result().await else {
        panic!("expected child exit")
    };
    assert!(stderr.starts_with("[stderr truncated]"));
    assert!(stderr.ends_with("tail marker\n"));
    assert!(stderr.len() < 66_000);
}

#[tokio::test]
async fn sdk_structured_multi_turn() {
    let session = KianaClient::connect(KianaOptions {
        json_schema: Some(json!({
            "type": "object",
            "properties": {"turn": {"type": "number", "minimum": 1.0}},
        })),
        ..options("structured")
    })
    .await
    .unwrap();
    for (prompt, expected_text, turn) in
        [("first", "first result", 1), ("second", "second result", 2)]
    {
        let mut query = session.query(prompt).await.unwrap();
        let result = result(&mut query).await;
        assert_eq!(result.result, expected_text);
        assert_eq!(result.structured_output, Some(json!({"turn": turn})));
        assert_eq!(result.num_turns, 1);
        assert!(query.next_event().await.is_none());
    }
    close(session).await.unwrap();
}

struct Decide;

impl PermissionHandler for Decide {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<PermissionPromptOutcome, PermissionError>> {
        Box::pin(async move {
            assert_eq!(request.tool_name, "Write");
            assert_eq!(request.input, json!({"requestId": "preserve me"}));
            match request.tool_use_id.as_deref() {
                Some("allow-id") => Ok(PermissionPromptOutcome::Allow {
                    updated_input: Some(json!({"path": "/sample", "size": 2.0})),
                    updated_permissions: Vec::new(),
                    tool_use_id: request.tool_use_id,
                }),
                Some("deny-id") => Ok(PermissionPromptOutcome::Deny {
                    message: "denied".into(),
                    interrupt: true,
                    tool_use_id: request.tool_use_id,
                }),
                Some("error-id") => Err(PermissionError::new("decision failed")),
                id => panic!("Unexpected tool use ID: {id:?}"),
            }
        })
    }
}

#[tokio::test]
async fn sdk_permission_callback() {
    let session = KianaClient::connect(KianaOptions {
        permission_handler: Some(Arc::new(Decide)),
        ..options("permission")
    })
    .await
    .unwrap();
    let mut query = session.query("permission").await.unwrap();
    let child_pid = pid(&mut query).await;
    for id in ["allow-id", "deny-id", "error-id"] {
        let ProtocolEvent::ControlRequest(request) = event(&mut query).await else {
            panic!("Expected permission request");
        };
        assert_eq!(request.request_id, id);
    }
    assert_eq!(
        result(&mut query).await.result,
        "permission responses received"
    );
    close(session).await.unwrap();
    assert_reaped(child_pid).await;
}

#[tokio::test]
async fn sdk_permission_closure_fills_in_the_tool_use_id() {
    timeout(TEST_TIMEOUT, async {
        let options = options("permission_closure").on_permission(|request, _| async move {
            assert_eq!(request.tool_name, "Write");
            Ok(PermissionPromptOutcome::deny("writes disabled"))
        });
        let session = KianaClient::connect(options.clone()).await.unwrap();
        let answer = session.prompt("permission").await.unwrap();
        assert_eq!(answer.text, "closure response received");
        close(session).await.unwrap();
    })
    .await
    .unwrap();
}

struct WaitForCancel {
    started: Mutex<Option<oneshot::Sender<()>>>,
    cancelled: Mutex<Option<oneshot::Sender<()>>>,
}

impl PermissionHandler for WaitForCancel {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<PermissionPromptOutcome, PermissionError>> {
        Box::pin(async move {
            assert_eq!(request.tool_use_id.as_deref(), Some("cancel-id"));
            self.started
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(())
                .unwrap();
            cancel.cancelled().await;
            self.cancelled
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(())
                .unwrap();
            Err("late decision".into())
        })
    }
}

#[tokio::test]
async fn sdk_permission_cancel() {
    let (started_tx, started) = oneshot::channel();
    let (cancelled_tx, cancelled) = oneshot::channel();
    let session = KianaClient::connect(KianaOptions {
        permission_handler: Some(Arc::new(WaitForCancel {
            started: Mutex::new(Some(started_tx)),
            cancelled: Mutex::new(Some(cancelled_tx)),
        })),
        ..options("cancel")
    })
    .await
    .unwrap();
    let mut query = session.query("cancel").await.unwrap();
    timeout(TEST_TIMEOUT, started).await.unwrap().unwrap();
    interrupt(&session).await;
    timeout(TEST_TIMEOUT, cancelled).await.unwrap().unwrap();
    interrupt(&session).await;
    assert_eq!(
        result(&mut query).await.result,
        "no late permission response"
    );
    close(session).await.unwrap();
}

#[tokio::test]
async fn sdk_interrupt_close() {
    let session = connect("interrupt").await;
    let (mut query, child_pid) = waiting_query(&session, "interrupt me").await;
    assert!(matches!(
        session.query("overlap").await,
        Err(SdkError::Protocol(_))
    ));
    interrupt(&session).await;
    assert_eq!(
        event(&mut query).await,
        ProtocolEvent::ControlResponse(ControlResponse::Success {
            request_id: "unmatched".into(),
            response: None,
        })
    );
    assert_eq!(result(&mut query).await.result, "interrupt acknowledged");
    close(session).await.unwrap();
    assert_reaped(child_pid).await;
}

#[tokio::test]
async fn configured_close_timeouts_bound_both_shutdown_stages() {
    let session = KianaClient::connect(KianaOptions {
        graceful_shutdown_timeout: Duration::from_millis(200),
        termination_timeout: Duration::from_millis(200),
        ..options("ignore-close")
    })
    .await
    .unwrap();
    let mut query = session.query("capture pid").await.unwrap();
    let child_pid = pid(&mut query).await;
    let error = close(session).await.unwrap_err();
    assert!(matches!(
        error,
        SdkError::Exit { code: None, stderr } if stderr == "received end_session\nreceived SIGTERM\n"
    ));
    assert_reaped(child_pid).await;
}

#[tokio::test]
async fn dropped_session_interrupts_the_turn_and_reaps_the_child() {
    timeout(TEST_TIMEOUT, async {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("shutdown-marker");
        let session = KianaClient::connect(KianaOptions {
            cwd: Some(directory.path().to_owned()),
            env: vec![("KIANA_SDK_DROP_MARKER".into(), "shutdown-marker".into())],
            ..options("dropped_session")
        })
        .await
        .unwrap();
        let mut query = session.query("in flight").await.unwrap();
        let child_pid = pid(&mut query).await;
        drop(session);
        assert!(result(&mut query).await.is_error());
        assert_reaped(child_pid).await;
        assert_eq!(
            std::fs::read_to_string(marker).unwrap(),
            "end_session acknowledged\n"
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn sdk_child_killed() {
    let session = connect("partial").await;
    let (mut query, child_pid) = waiting_query(&session, "hold").await;
    // SAFETY: PID 来自当前测试启动且仍在等待输入的 fixture。
    assert_eq!(unsafe { libc::kill(child_pid, libc::SIGKILL) }, 0);
    assert!(matches!(
        timeout(TEST_TIMEOUT, query.result()).await.unwrap(),
        Err(SdkError::Exit { code: None, stderr }) if stderr == "stopped mid-result\n"
    ));
    assert!(query.next_event().await.is_none());
    assert_reaped(child_pid).await;
    assert!(matches!(
        close(session).await,
        Err(SdkError::Exit { code: None, .. })
    ));
}
