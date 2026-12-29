//! Execute serial, cancellable provider attempts and retain the final retry hint.

use std::future::Future;
use std::time::Duration;

use super::{
    AbortScope, ProviderError, ProviderRetryOptions, RateLimitRetry, RetryDeadline,
    create_abort_error, get_retry_delay_ms, is_retryable_provider_error, local_retry_delay_ms,
    rate_limit::exceeds_deadline, validate_server_retry_delay_ms,
};
use crate::error::{AiError, AiErrorKind};

#[allow(clippy::result_large_err)]
async fn abortable_sleep(delay_ms: f64, signal: Option<&AbortScope>) -> Result<(), AiError> {
    let sleep = crate::timers::sleep(Duration::from_millis(delay_ms.max(0.0).ceil() as u64));
    let Some(scope) = signal else {
        sleep.await;
        return Ok(());
    };
    let token = scope.token();
    tokio::select! {
        biased;
        _ = token.cancelled() => Err(create_abort_error()),
        _ = sleep => Ok(()),
    }
}

/// Execute the SDK request and any configured retries. A retry receives a fresh
/// request and starts only when the previous attempt and its wait have finished.
/// Cancellation is checked after a failed attempt and during the wait.
#[allow(clippy::result_large_err)]
pub async fn retry_provider_request<T, F, Fut>(
    request: F,
    options: ProviderRetryOptions,
) -> Result<T, AiError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ProviderError>>,
{
    retry_provider_request_before(request, options, None).await
}

#[allow(clippy::result_large_err)]
pub(crate) async fn retry_provider_request_before<T, F, Fut>(
    mut request: F,
    options: ProviderRetryOptions,
    deadline: Option<RetryDeadline>,
) -> Result<T, AiError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ProviderError>>,
{
    let max_retries = options.max_retries.unwrap_or(0);
    for attempt in 0.. {
        let error = match request().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        if options.signal.as_ref().is_some_and(AbortScope::is_aborted) {
            return Err(create_abort_error());
        }
        let retryable = is_retryable_provider_error(&error)
            && !error
                .status
                .is_some_and(|status| options.no_retry_statuses.contains(&status));
        let delay = retry_delay(&error, &options, deadline, attempt, max_retries, retryable)?;
        if let Some(observer) = &options.on_retry {
            observer.fire(
                error.status,
                &error.message,
                (attempt as u32).saturating_add(1),
                delay.max(0.0).ceil() as u64,
            );
        }
        abortable_sleep(delay, options.signal.as_ref()).await?;
    }
    unreachable!("retry loop always returns within its configured attempt budget")
}

#[allow(clippy::result_large_err)]
fn retry_delay(
    error: &ProviderError,
    options: &ProviderRetryOptions,
    deadline: Option<RetryDeadline>,
    attempt: u64,
    max_retries: u64,
    retryable: bool,
) -> Result<f64, AiError> {
    let terminal = || AiError::new(AiErrorKind::Other, error.message.clone());
    if let Some((hint, delay)) = RateLimitRetry::from_provider_error(error) {
        let capped =
            validate_server_retry_delay_ms(delay, options.max_retry_delay_ms, &error.message);
        if !retryable || hint.unrepresentable() || exceeds_deadline(delay, deadline) {
            return Err(hint.block().into_error(terminal()));
        }
        if let Err(message) = capped {
            let error = if attempt < max_retries {
                AiError::new(AiErrorKind::Other, message)
            } else {
                terminal()
            };
            return Err(hint.block().into_error(error));
        }
        return if attempt == max_retries {
            Err(hint.into_error(terminal()))
        } else {
            Ok(delay)
        };
    }
    if !retryable || attempt == max_retries {
        return Err(terminal());
    }
    let retry_index = attempt.min(u64::from(u32::MAX)) as u32;
    if error.status == Some(429) {
        return Ok(local_retry_delay_ms(retry_index));
    }
    get_retry_delay_ms(error, retry_index, options.max_retry_delay_ms)
        .map_err(|message| AiError::new(AiErrorKind::Other, message))
}
