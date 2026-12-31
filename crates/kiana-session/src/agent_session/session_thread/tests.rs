use std::future::pending;

use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bound_dispatch_constructs_non_send_future_on_owner() {
    let host = tokio::task::LocalSet::new();
    host.run_until(async {
        let owner = std::thread::current().id();
        let bridge = SessionThreadBridge::bind();
        let worker = tokio::spawn(async move {
            assert_ne!(std::thread::current().id(), owner);
            bridge
                .dispatch(None, move || async move {
                    let actual = Rc::new(std::thread::current().id());
                    tokio::task::yield_now().await;
                    *actual
                })
                .await
        });
        assert_eq!(worker.await.unwrap(), Ok(owner));
    })
    .await;
}

#[tokio::test]
async fn distinguishes_panic_and_stopped_driver_from_normal_none() {
    let host = tokio::task::LocalSet::new();
    let bridge = host
        .run_until(async {
            let bridge = SessionThreadBridge::bind();
            assert_eq!(
                bridge.dispatch(None, || async { None::<()> }).await,
                Ok(None)
            );
            let failure: Result<(), BridgeError> = bridge
                .dispatch(None, || async { panic!("bridge regression test") })
                .await;
            assert_eq!(failure, Err(BridgeError::TaskPanicked));
            bridge
        })
        .await;
    drop(host);
    assert_eq!(
        bridge.dispatch(None, || async {}).await,
        Err(BridgeError::DriverStopped)
    );
}

#[tokio::test(start_paused = true)]
async fn queued_dispatch_times_out_if_host_stops_polling() {
    let host = tokio::task::LocalSet::new();
    let bridge = host.run_until(async { SessionThreadBridge::bind() }).await;
    assert_eq!(
        bridge.dispatch(None, || async {}).await,
        Err(BridgeError::TimedOut)
    );
}

#[tokio::test]
async fn cancelling_dispatch_stops_running_task() {
    struct NotifyOnDrop(Option<tokio::sync::oneshot::Sender<()>>);

    impl Drop for NotifyOnDrop {
        fn drop(&mut self) {
            let _ = self.0.take().unwrap().send(());
        }
    }

    let host = tokio::task::LocalSet::new();
    host.run_until(async {
        let bridge = SessionThreadBridge::bind();
        let signal = CancellationToken::new();
        let (started, running) = tokio::sync::oneshot::channel();
        let (closed, dropped) = tokio::sync::oneshot::channel();
        let request = tokio::spawn(bridge.dispatch(Some(signal.clone()), move || async move {
            let _guard = NotifyOnDrop(Some(closed));
            started.send(()).unwrap();
            pending::<()>().await;
        }));
        running.await.unwrap();
        signal.cancel();
        assert_eq!(request.await.unwrap(), Err(BridgeError::Cancelled));
        tokio::time::timeout(Duration::from_secs(1), dropped)
            .await
            .unwrap()
            .unwrap();
    })
    .await;
}

#[test]
fn synchronous_wait_returns_timed_out_for_pending_future() {
    let timeout = Duration::from_millis(20);
    assert_eq!(
        run_local_blocking(pending::<()>(), None, timeout),
        Err(BridgeError::TimedOut)
    );
}

#[test]
fn synchronous_wait_wakes_when_cancelled_from_another_thread() {
    let token = CancellationToken::new();
    let peer = token.clone();
    let (started, running) = std::sync::mpsc::channel();
    let cancel = std::thread::spawn(move || {
        running.recv().unwrap();
        peer.cancel();
    });
    let future = async move {
        started.send(()).unwrap();
        pending::<()>().await;
    };
    assert_eq!(
        run_local_blocking(future, Some(&token), Duration::from_secs(1)),
        Err(BridgeError::Cancelled)
    );
    cancel.join().unwrap();
}

#[tokio::test]
async fn detached_dispatch_can_commit_after_caller_drops() {
    let host = tokio::task::LocalSet::new();
    host.run_until(async {
        let bridge = SessionThreadBridge::bind();
        let (start, started) = tokio::sync::oneshot::channel();
        let (resume, suspended) = tokio::sync::oneshot::channel();
        let (finish, finished) = tokio::sync::oneshot::channel();
        let request = tokio::spawn(bridge.dispatch_detached(move || async move {
            start.send(()).unwrap();
            suspended.await.unwrap();
            finish.send(()).unwrap();
        }));
        started.await.unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        resume.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), finished)
            .await
            .unwrap()
            .unwrap();
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_recent_reply_does_not_make_a_paused_host_live() {
    let host = tokio::task::LocalSet::new();
    host.run_until(async {
        let _local = session_local_set().unwrap();
        assert!(session_local_driver_is_live().await);
    })
    .await;
    // The host still exists, but it is no longer driving its local tasks.
    assert!(
        !session_local_driver_is_live().await,
        "paused host reused a stale reply"
    );
    host.run_until(async {
        assert!(session_local_driver_is_live().await);
    })
    .await;
}
