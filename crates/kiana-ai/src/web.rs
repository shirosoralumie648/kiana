//! Bridges browser/Worker callbacks to Send futures without moving a JS
//! handle across threads. Dropping a pending sleep clears the host timer.
use futures::channel::oneshot;
use std::time::Duration;
use wasm_bindgen::prelude::*;
pub use web_time::Instant;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = setTimeout)]
    fn start(callback: &Closure<dyn FnMut()>, ms: i32) -> JsValue;
    #[wasm_bindgen(js_name = clearTimeout)]
    fn clear(ticket: &JsValue);
}

pub async fn sleep(duration: Duration) {
    let (mut tx, rx) = oneshot::channel::<()>();
    wasm_bindgen_futures::spawn_local(async move {
        let (fire, fired) = oneshot::channel::<()>();
        let callback = Closure::once(move || {
            let _ = fire.send(());
        });
        let ticket = start(&callback, duration.as_millis().min(i32::MAX as u128) as i32);
        tokio::select! {
            _ = tx.cancellation() => clear(&ticket),
            _ = fired => { let _ = tx.send(()); },
        }
    });
    let _ = rx.await;
}

pub async fn timeout<F: Future>(duration: Duration, work: F) -> Result<F::Output, ()> {
    tokio::select! {
        biased;
        value = work => Ok(value),
        _ = sleep(duration) => Err(()),
    }
}

pub async fn timeout_at<F: Future>(deadline: Instant, work: F) -> Result<F::Output, ()> {
    timeout(deadline.saturating_duration_since(Instant::now()), work).await
}

/// Like dropping a Tokio JoinHandle, dropping the receiver detaches the
/// operation. A credential refresh can therefore commit after caller abort.
pub(crate) fn spawn<T: 'static>(
    operation: impl Future<Output = T> + 'static,
) -> oneshot::Receiver<T> {
    let (tx, rx) = oneshot::channel();
    wasm_bindgen_futures::spawn_local(async move {
        let _ = tx.send(operation.await);
    });
    rx
}
