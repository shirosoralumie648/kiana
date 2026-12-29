//! Evaluation-only transport guard. A permit is consumed before any I/O and
//! remains consumed after errors or cancellation.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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

struct OnceClient {
    inner: SharedHttpClient,
    permit: Permit,
}

impl HttpClient for OnceClient {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        if !self.permit.claim() {
            return Box::pin(async {
                Err(HttpError::new("review trial request already attempted"))
            });
        }
        self.inner.execute(request, signal)
    }
}

pub(super) fn once(inner: SharedHttpClient) -> SharedHttpClient {
    Arc::new(OnceClient {
        inner,
        permit: Permit::default(),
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
        let first = once(inner);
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
    }

    #[test]
    fn review_trial_permit_is_not_released_after_first_attempt() {
        let permit = Permit::default();
        assert!(permit.claim());
        assert!(!permit.claim());
        assert!(!permit.claim());
    }
}
