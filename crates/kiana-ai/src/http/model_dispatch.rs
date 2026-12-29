//! Per-attempt admission at the built-in transport boundary.

use super::HttpError;
use std::future::Future;
use std::sync::Arc;

/// Runs the first transport poll under the caller's admission lock and records its lifetime.
/// The callback must run synchronously, exactly once after admission, and never after denial.
pub trait ModelDispatch: Send + Sync {
    fn submit(&self, start: &mut dyn FnMut()) -> Result<DispatchReceipt, HttpError>;
}

/// Completes the local attempt receipt even when the transport future or body is dropped.
pub struct DispatchReceipt(Option<Box<dyn FnOnce() + Send>>);

impl DispatchReceipt {
    pub fn new(finish: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(finish)))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn track_body(self, body: super::ByteStream) -> super::ByteStream {
        use futures::StreamExt;
        Box::pin(futures::stream::unfold(
            (body, self),
            |(mut body, receipt)| async move { body.next().await.map(|item| (item, (body, receipt))) },
        ))
    }
}

impl Drop for DispatchReceipt {
    fn drop(&mut self) {
        if let Some(finish) = self.0.take() {
            finish();
        }
    }
}

tokio::task_local! {
    static DISPATCH: Arc<dyn ModelDispatch>;
}

/// Attach an admission controller to built-in model transport attempts in this stream.
pub async fn with_model_dispatch<F: Future>(
    dispatch: Arc<dyn ModelDispatch>,
    future: F,
) -> F::Output {
    DISPATCH.scope(dispatch, future).await
}

pub(crate) fn current_model_dispatch() -> Option<Arc<dyn ModelDispatch>> {
    DISPATCH.try_with(Arc::clone).ok()
}

/// Run precisely the transport's first poll under admission. Connection setup and
/// response processing can continue after the lock is released.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn dispatch_model_attempt<F: Future>(
    transport: F,
    signal: Option<&tokio_util::sync::CancellationToken>,
) -> Result<(F::Output, Option<DispatchReceipt>), HttpError> {
    use std::future::poll_fn;
    use std::task::Poll;
    use tokio_util::sync::CancellationToken;

    let Some(dispatch) = current_model_dispatch() else {
        return Ok((transport.await, None));
    };
    let mut transport = std::pin::pin!(transport);
    let mut receipt = None;
    let result = poll_fn(|cx| {
        if receipt.is_some() {
            return transport.as_mut().poll(cx).map(Ok);
        }
        if signal.is_some_and(CancellationToken::is_cancelled) {
            return Poll::Ready(Err(HttpError::new(super::reqwest_client::ABORTED_MESSAGE)));
        }
        let mut result = Poll::Pending;
        match dispatch.submit(&mut || result = transport.as_mut().poll(cx)) {
            Ok(started) => {
                receipt = Some(started);
                result.map(Ok)
            }
            Err(error) => Poll::Ready(Err(error)),
        }
    })
    .await?;
    Ok((result, receipt))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    #[derive(Default)]
    struct Control {
        closed: AtomicBool,
        ended: Arc<AtomicUsize>,
    }

    impl ModelDispatch for Control {
        fn submit(&self, start: &mut dyn FnMut()) -> Result<DispatchReceipt, HttpError> {
            if self.closed.load(Ordering::SeqCst) {
                return Err(HttpError::model_blocked("closed"));
            }
            start();
            let ended = self.ended.clone();
            Ok(DispatchReceipt::new(move || {
                ended.fetch_add(1, Ordering::SeqCst);
            }))
        }
    }

    #[tokio::test]
    async fn closeout_before_transport_poll_denies_new_attempt_and_preserves_started_response() {
        let control = Arc::new(Control::default());
        let started = Arc::new(Notify::new());
        let next = Arc::new(Notify::new());
        let (result, output) = tokio::sync::oneshot::channel();
        let started_for_transport = started.clone();
        let next_for_transport = next.clone();

        with_model_dispatch(control.clone(), async move {
            // Exercise the producer executor that providers use after their setup returns.
            crate::api::lazy::spawn_forward(async move {
                let (first, receipt) = dispatch_model_attempt(
                    async {
                        started_for_transport.notify_one();
                        next_for_transport.notified().await;
                        "first answer"
                    },
                    None,
                )
                .await
                .unwrap();
                assert_eq!(first, "first answer");
                drop(receipt);
                let blocked = dispatch_model_attempt(
                    async {
                        panic!("a new transport must not be polled after blocking");
                    },
                    None,
                )
                .await;
                assert!(blocked.is_err());
                result.send(first).unwrap();
            });
        })
        .await;

        tokio::select! {
            _ = started.notified() => {}
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {
                panic!("the provider did not reach its transport boundary");
            }
        }
        control.closed.store(true, Ordering::SeqCst);
        next.notify_one();
        assert_eq!(output.await.unwrap(), "first answer");
        assert_eq!(control.ended.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cancelled_before_first_poll_creates_no_attempt() {
        let control = Arc::new(Control::default());
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let result = with_model_dispatch(
            control.clone(),
            dispatch_model_attempt(
                async { panic!("cancelled transport must not be polled") },
                Some(&cancellation),
            ),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(control.ended.load(Ordering::SeqCst), 0);
    }
}
