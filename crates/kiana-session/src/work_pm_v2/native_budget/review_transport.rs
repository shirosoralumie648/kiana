//! Evaluation-only transport guard and bounded, content-free observations.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use kiana_ai::http::{
    BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, SharedHttpClient,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Permit(AtomicBool);
impl Permit {
    fn claim(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

/// A transport invocation is not evidence that a server received a request.
#[derive(Default)]
pub(super) struct Trace {
    calls: AtomicU64,
    rejected: AtomicU64,
    outcome: AtomicU8,
}
impl Trace {
    #[cfg(any(test, feature = "eval-review"))]
    pub(super) fn snapshot(&self) -> (u64, u64, &'static str) {
        let outcome = match self.outcome.load(Ordering::Acquire) {
            0 => "not_observed",
            1 => "pending",
            2 => "http_2xx",
            3 => "http_4xx",
            4 => "http_5xx",
            5 => "http_other",
            6 => "transport_error",
            _ => "unknown",
        };
        (
            self.calls.load(Ordering::Acquire),
            self.rejected.load(Ordering::Acquire),
            outcome,
        )
    }
}

fn response_bucket(status: u16) -> u8 {
    match status {
        200..=299 => 2,
        400..=499 => 3,
        500..=599 => 4,
        _ => 5,
    }
}

struct OnceClient {
    inner: SharedHttpClient,
    permit: Permit,
    trace: Arc<Trace>,
}
impl HttpClient for OnceClient {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        if !self.permit.claim() {
            self.trace.rejected.fetch_add(1, Ordering::Relaxed);
            return Box::pin(async {
                Err(HttpError::new("review trial request already attempted"))
            });
        }
        self.trace.calls.fetch_add(1, Ordering::Relaxed);
        self.trace.outcome.store(1, Ordering::Release);
        let future = self.inner.execute(request, signal);
        Box::pin(async move {
            let result = future.await;
            let outcome = match &result {
                Ok(response) => response_bucket(response.response.status),
                Err(_) => 6,
            };
            self.trace.outcome.store(outcome, Ordering::Release);
            result
        })
    }
}

pub(super) fn once(inner: SharedHttpClient, trace: Arc<Trace>) -> SharedHttpClient {
    Arc::new(OnceClient {
        inner,
        permit: Permit::default(),
        trace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn review_trial_invalid_request_consumes_shared_transport_permit_without_network() {
        let raw = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .unwrap();
        let inner = kiana_ai::http::reqwest_client::ReqwestHttpClient::from_client(raw).shared();
        let trace = Arc::new(Trace::default());
        let first = once(inner, trace.clone());
        let second = first.clone();
        let request = HttpRequest::default(); // Invalid method and URL fail before I/O.
        assert!(first.execute(request.clone(), None).await.is_err());
        let error = match second.execute(request, None).await {
            Err(error) => error,
            Ok(_) => panic!("second attempt must be refused"),
        };
        assert!(
            error
                .to_string()
                .contains("review trial request already attempted")
        );
        assert_eq!(trace.snapshot(), (1, 1, "transport_error"));
        assert_eq!(response_bucket(200), 2);
        assert_eq!(response_bucket(400), 3);
        assert_eq!(response_bucket(500), 4);
        assert_eq!(response_bucket(302), 5);
    }
    #[test]
    fn review_trial_permit_is_not_released_after_first_attempt() {
        let permit = Permit::default();
        assert!(permit.claim());
        assert!(!permit.claim());
        assert!(!permit.claim());
    }
}
