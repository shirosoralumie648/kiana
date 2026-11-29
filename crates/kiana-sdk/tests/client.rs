#![cfg(unix)]

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_sdk::{
    BoxFuture, CancellationToken, ControlResponse, KianaClient, KianaOptions, KianaSession,
    PermissionError, PermissionHandler, PermissionPromptOutcome, PermissionPromptRequest,
    ProtocolEvent, Query, ResultObject, SdkError,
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

    let error = KianaClient::connect(KianaOptions {
        executable: cwd.path().join("missing-kiana"),
        ..KianaOptions::default()
    })
    .await
    .unwrap_err();
    assert!(matches!(error, SdkError::Spawn(error) if error.kind() == io::ErrorKind::NotFound));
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

    let session = connect("ignore-close").await;
    let mut query = session.query("capture pid").await.unwrap();
    let child_pid = pid(&mut query).await;
    let error = timeout(Duration::from_secs(10), session.close())
        .await
        .unwrap()
        .unwrap_err();
    assert!(matches!(
        error,
        SdkError::Exit { code: None, stderr } if stderr == "received end_session\nreceived SIGTERM\n"
    ));
    assert_reaped(child_pid).await;

    let session = connect("hold").await;
    let (mut query, child_pid) = waiting_query(&session, "hold").await;
    drop(session);
    assert!(matches!(
        timeout(TEST_TIMEOUT, query.result()).await.unwrap(),
        Err(SdkError::Exit { code: None, .. })
    ));
    assert_reaped(child_pid).await;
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
