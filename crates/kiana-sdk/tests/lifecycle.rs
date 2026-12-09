#![cfg(unix)]

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kiana_sdk::{
    BoxFuture, CancellationToken, KianaClient, KianaOptions, KianaSession, PermissionError,
    PermissionHandler, PermissionPromptOutcome, PermissionPromptRequest, ProtocolEvent, Query,
    SdkError,
};
use tokio::time::{sleep, timeout};

const TEST_TIMEOUT: Duration = Duration::from_secs(3);

async fn connect(
    mode: &str,
    permission_handler: Option<Arc<dyn PermissionHandler>>,
) -> KianaSession {
    KianaClient::connect(KianaOptions {
        executable: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-kiana.sh"),
        extra_args: vec![mode.into()],
        permission_handler,
        ..KianaOptions::default()
    })
    .await
    .unwrap()
}

async fn fixture_pid(query: &mut Query) -> i32 {
    let Some(Ok(ProtocolEvent::Header(header))) = query.next_event().await else {
        panic!("expected fixture session header");
    };
    i32::try_from(header["pid"].as_i64().unwrap()).unwrap()
}

async fn assert_reaped(pid: i32) {
    loop {
        // SAFETY: 信号 0 只检查 fixture 的 PID 是否仍存在。
        if unsafe { libc::kill(pid, 0) } == -1 {
            assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
}

struct Panics;

impl PermissionHandler for Panics {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<PermissionPromptOutcome, PermissionError>> {
        assert_ne!(request.tool_use_id.as_deref(), Some("sync-panic"));
        Box::pin(async move {
            tokio::task::yield_now().await;
            assert_ne!(request.tool_use_id.as_deref(), Some("async-panic"));
            Err("handler still available".into())
        })
    }
}

#[tokio::test]
async fn permission_panics_reject_the_request_and_keep_the_query_alive() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("permission_panic", Some(Arc::new(Panics))).await;
        let mut query = session.query("panic test").await.unwrap();
        let pid = fixture_pid(&mut query).await;
        assert_eq!(
            query.result().await.unwrap().result,
            "query completed after callback panics"
        );
        session.close().await.unwrap();
        assert_reaped(pid).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn closed_stdout_reaps_a_child_still_waiting_on_stdin() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("stdout_eof", None).await;
        let mut query = session.query("read failure").await.unwrap();
        let pid = fixture_pid(&mut query).await;
        assert!(
            matches!(query.result().await, Err(SdkError::Protocol(message))
            if message.contains("stdout closed before the child exited"))
        );
        assert_reaped(pid).await;
        assert!(
            matches!(session.close().await, Err(SdkError::Protocol(message))
            if message.contains("stdout closed before the child exited"))
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn invalid_stdout_frame_fails_pending_query_and_control() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("stdout_bad_line", None).await;
        let mut query = session.query("read failure").await.unwrap();
        let pid = fixture_pid(&mut query).await;
        let (query, interrupt) = tokio::join!(query.result(), session.interrupt());
        let Err(SdkError::Protocol(query_error)) = query else {
            panic!("expected a query protocol error");
        };
        let Err(SdkError::Protocol(control_error)) = interrupt else {
            panic!("expected a control protocol error");
        };
        assert!(query_error.contains("Invalid JSONL message"));
        assert_eq!(query_error, control_error);
        assert_reaped(pid).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn acknowledged_exit_one_accepts_failed_interrupted_and_inflight_turns() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("failed_turn", None).await;
        let mut query = session.query("fail").await.unwrap();
        assert!(query.result().await.unwrap().is_error());
        session.close().await.unwrap();

        let session = connect("failed_interrupt", None).await;
        let mut query = session.query("interrupt me").await.unwrap();
        session.interrupt().await.unwrap();
        assert!(query.result().await.unwrap().is_error());
        session.close().await.unwrap();

        let session = connect("close_inflight", None).await;
        let mut query = session.query("fail").await.unwrap();
        let pid = fixture_pid(&mut query).await;
        session.close().await.unwrap();
        assert!(query.result().await.unwrap().is_error());
        assert_reaped(pid).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn exit_one_requires_a_matching_ack_and_the_latest_delivered_result_to_be_failed() {
    timeout(TEST_TIMEOUT, async {
        for mode in [
            "failed_without_ack",
            "failed_wrong_ack",
            "failed_then_success",
        ] {
            let session = connect(mode, None).await;
            let mut query = session.query("fail").await.unwrap();
            assert!(query.result().await.unwrap().is_error());
            if mode == "failed_then_success" {
                let mut query = session.query("recover").await.unwrap();
                assert!(!query.result().await.unwrap().is_error());
            }
            assert!(matches!(
                session.close().await,
                Err(SdkError::Exit { code: Some(1), .. })
            ));
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn matching_ack_does_not_mask_signal_or_stdout_error() {
    timeout(TEST_TIMEOUT, async {
        let session = connect("failed_bad_stdout", None).await;
        let mut query = session.query("fail").await.unwrap();
        assert!(query.result().await.unwrap().is_error());
        assert!(
            matches!(session.close().await, Err(SdkError::Protocol(message))
            if message.contains("Invalid JSONL message"))
        );

        let session = connect("failed_with_signal", None).await;
        let mut query = session.query("fail").await.unwrap();
        assert!(query.result().await.unwrap().is_error());
        assert!(matches!(
            session.close().await,
            Err(SdkError::Exit { code: None, .. })
        ));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn exit_one_after_sigterm_escalation_is_not_graceful() {
    timeout(Duration::from_secs(10), async {
        let session = connect("failed_traps_term", None).await;
        let mut query = session.query("fail").await.unwrap();
        let pid = fixture_pid(&mut query).await;
        assert!(query.result().await.unwrap().is_error());
        assert!(matches!(
            session.close().await,
            Err(SdkError::Exit { code: Some(1), .. })
        ));
        assert_reaped(pid).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn exit_zero_requires_end_session_success() {
    timeout(TEST_TIMEOUT, async {
        for (mode, expected) in [
            (
                "clean_without_ack",
                "Kiana exited before acknowledging end_session",
            ),
            ("clean_reject_end", "end rejected"),
        ] {
            let session = connect(mode, None).await;
            let mut query = session.query("finish").await.unwrap();
            assert!(!query.result().await.unwrap().is_error());
            assert!(
                matches!(session.close().await, Err(SdkError::Protocol(message))
                if message == expected)
            );
        }
    })
    .await
    .unwrap();
}
