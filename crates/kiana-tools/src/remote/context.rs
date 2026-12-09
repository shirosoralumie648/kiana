//! Cancellation passed to filesystem and shell operations.

use std::error::Error;
use std::fmt::{self, Debug};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio_util::sync::CancellationToken;

pub trait Context: Debug + Send + Sync {
    fn abort_signal(&self) -> Option<AbortSignal>;
}

#[derive(Debug)]
pub struct BackgroundContext;

impl Context for BackgroundContext {
    fn abort_signal(&self) -> Option<AbortSignal> {
        None
    }
}

pub static BACKGROUND_CONTEXT: BackgroundContext = BackgroundContext;

#[derive(Clone, Debug)]
pub enum AbortReason {
    Error(Arc<dyn Error + Send + Sync>),
    DomException { name: String, message: String },
    Value(serde_json::Value),
}

impl Default for AbortReason {
    fn default() -> Self {
        Self::DomException {
            name: "AbortError".to_owned(),
            message: "This operation was aborted".to_owned(),
        }
    }
}

type Callback = Box<dyn Fn(AbortReason) + Send + Sync>;

#[derive(Default)]
struct State {
    reason: Option<Arc<AbortReason>>,
    callbacks: Vec<(u64, Callback)>,
    next_id: u64,
}

#[derive(Default)]
struct Signal {
    state: Mutex<State>,
    token: CancellationToken,
}

impl Signal {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[derive(Clone, Default)]
pub struct AbortSignal(Arc<Signal>);

impl Debug for AbortSignal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AbortSignal")
            .field("aborted", &self.is_aborted())
            .finish()
    }
}

impl Context for AbortSignal {
    fn abort_signal(&self) -> Option<AbortSignal> {
        Some(self.clone())
    }
}

impl AbortSignal {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores the first reason, wakes asynchronous waiters, then notifies registered listeners.
    pub fn abort(&self, reason: Option<AbortReason>) {
        let (reason, callbacks) = {
            let mut state = self.0.state();
            if state.reason.is_some() {
                return;
            }
            let reason = Arc::new(reason.unwrap_or_default());
            state.reason = Some(Arc::clone(&reason));
            (reason, std::mem::take(&mut state.callbacks))
        };
        // A waker or listener can reenter this signal. Notify them outside the lock.
        let mut panic = catch_unwind(AssertUnwindSafe(|| self.0.token.cancel())).err();
        for (_, callback) in callbacks {
            let result = catch_unwind(AssertUnwindSafe(|| callback((*reason).clone())));
            if panic.is_none() {
                panic = result.err();
            }
        }
        if let Some(payload) = panic {
            resume_unwind(payload);
        }
    }

    pub fn abort_without_reason(&self) {
        self.abort(None);
    }

    pub fn is_aborted(&self) -> bool {
        self.0.state().reason.is_some()
    }

    pub fn reason(&self) -> Option<AbortReason> {
        let reason = self.0.state().reason.clone();
        reason.as_deref().cloned()
    }

    pub(in crate::remote) fn token(&self) -> &CancellationToken {
        &self.0.token
    }

    /// Registers a synchronous listener. If already aborted, invokes it immediately.
    pub fn on_abort(
        &self,
        callback: impl Fn(AbortReason) + Send + Sync + 'static,
    ) -> AbortSubscription {
        let mut state = self.0.state();
        if let Some(reason) = state.reason.clone() {
            drop(state);
            callback((*reason).clone());
            return AbortSubscription(None);
        }
        let id = state.next_id;
        state.next_id += 1;
        state.callbacks.push((id, Box::new(callback)));
        AbortSubscription(Some((Arc::clone(&self.0), id)))
    }
}

/// Dropping this handle unregisters the listener if cancellation has yet to take it.
pub struct AbortSubscription(Option<(Arc<Signal>, u64)>);

impl Drop for AbortSubscription {
    fn drop(&mut self) {
        if let Some((signal, id)) = self.0.take() {
            let mut state = signal.state();
            let removed = state
                .callbacks
                .iter()
                .position(|(candidate, _)| *candidate == id)
                .map(|index| state.callbacks.remove(index));
            drop(state);
            drop(removed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn first_reason_is_shared_with_waiters_and_late_listeners() {
        let signal = AbortSignal::new();
        let observer = signal.clone();
        let waiter = tokio::spawn(async move {
            observer.token().cancelled().await;
            observer.reason()
        });
        let first = serde_json::json!("first");
        signal.abort(Some(AbortReason::Value(first.clone())));
        signal.abort_without_reason();

        let Some(AbortReason::Value(reason)) = waiter.await.unwrap() else {
            panic!("waiter should see the first reason");
        };
        assert_eq!(reason, first);

        let observed = Arc::new(Mutex::new(None));
        let listener = Arc::clone(&observed);
        let _subscription = signal.on_abort(move |reason| {
            *listener.lock().unwrap() = Some(reason);
        });
        assert!(matches!(
            observed.lock().unwrap().as_ref(),
            Some(AbortReason::Value(reason)) if reason == &first
        ));
    }

    #[test]
    fn dropping_subscription_releases_listener() {
        let signal = AbortSignal::new();
        let subscription = signal.on_abort(|_| panic!("released listener should not run"));
        drop(subscription);
        signal.abort_without_reason();
        assert!(signal.is_aborted());
    }
}
