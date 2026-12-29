//! Cancellable retries for the Google transport and the final 429 retry hint.

use super::{GoogleAttemptFailure, GoogleFailure};
use crate::types::StreamOptions;
use crate::utils::provider_retry::{
    ProviderError, RateLimitRetry, exceeds_deadline, get_retry_delay_ms,
    is_retryable_provider_error,
};

pub(super) async fn retry_google_attempt<T, F, Fut>(
    mut request: F,
    options: &StreamOptions,
    max_retries: Option<u32>,
    final_retry_hint: &mut Option<RateLimitRetry>,
) -> Result<T, GoogleFailure>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, GoogleAttemptFailure>>,
{
    let max_retries = max_retries.unwrap_or(0);
    let mut retry_index = 0;
    loop {
        let attempt = match request().await {
            Ok(value) => return Ok(value),
            Err(attempt) => attempt,
        };
        if options.signal.as_ref().is_some_and(|s| s.is_cancelled()) {
            return Err(GoogleFailure::new("Request aborted"));
        }
        let status = attempt.response_status.or(attempt.error.status);
        let provider_error = ProviderError {
            message: attempt.error.message.clone(),
            status,
            header: attempt.retry_after.map(|retry_after| {
                std::sync::Arc::new(move |name: &str| {
                    (name == "retry-after").then(|| retry_after.clone())
                }) as _
            }),
        };
        let retryable = if let Some(retryable) = attempt.transport_retryable {
            retryable
        } else if status.is_some() {
            is_retryable_provider_error(&provider_error)
        } else {
            transient_google_transport(&attempt.error.message)
        };
        let hint = RateLimitRetry::from_provider_error(&provider_error);
        let delay_ms = get_retry_delay_ms(
            &provider_error,
            retry_index.min(4),
            options.max_retry_delay_ms,
        );
        if let Some((hint, server_delay)) = hint {
            let blocked = !retryable
                || hint.unrepresentable()
                || delay_ms.is_err()
                || exceeds_deadline(server_delay, options.retry_deadline);
            if blocked || retry_index == max_retries {
                let hint = if blocked { hint.block() } else { hint };
                *final_retry_hint = Some(hint);
                let mut error = attempt.error;
                if retryable
                    && retry_index < max_retries
                    && let Err(message) = delay_ms
                {
                    error.message = message;
                }
                return Err(error);
            }
        }
        if retry_index == max_retries || !retryable {
            return Err(attempt.error);
        }
        let delay_ms = delay_ms.map_err(|message| GoogleFailure {
            message,
            ..attempt.error
        })?;
        options.notify_retry(status, &provider_error.message, retry_index + 1, delay_ms);
        let delay = crate::timers::sleep(std::time::Duration::from_millis(
            delay_ms.max(0.0).ceil() as u64,
        ));
        if let Some(signal) = options.signal.as_ref() {
            tokio::select! {
                biased;
                _ = signal.cancelled() => return Err(GoogleFailure::new("Request aborted")),
                _ = delay => {}
            }
        } else {
            delay.await;
        }
        retry_index += 1;
    }
}

fn transient_google_transport(message: &str) -> bool {
    use crate::http::reqwest_client::{TERMINATED_MESSAGE, TIMEOUT_MESSAGE};

    // Compatibility for errors returned without a transport category.
    if matches!(
        message,
        "fetch failed" | TERMINATED_MESSAGE | TIMEOUT_MESSAGE
    ) {
        return true;
    }
    let message = message.to_ascii_lowercase();
    [
        "network error",
        "connection reset",
        "connection closed",
        "connection refused",
        "econnreset",
        "eai_again",
        "socket hang up",
        "broken pipe",
        "epipe",
        "timed out",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}
