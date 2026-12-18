//! 从 HTTP 层保留的错误类别识别分类请求的传输失败，供上层决定是否重试。

use tokio_util::sync::CancellationToken;

use super::{
    ClassifierHttpError, HttpError, PostErrorStyle, ProviderError, is_timeout_failure,
    provider_error_not_retryable, timeout_error,
};

pub(super) fn diagnosed_transport_failure(
    error: &HttpError,
) -> Option<(ClassifierHttpError, ProviderError)> {
    let header = error.retry_override()?;
    let mut diagnosis = ClassifierHttpError::new(error.message.clone());
    diagnosis.status = error.status;
    diagnosis.is_timeout = error.is_timeout();
    Some((
        diagnosis,
        ProviderError {
            message: error.message.clone(),
            status: error.status,
            header: Some(header),
        },
    ))
}

pub(super) fn classify_send_failure(
    error: HttpError,
    style: PostErrorStyle<'_>,
    timeout_ms: Option<u64>,
    signal: &Option<CancellationToken>,
) -> (ClassifierHttpError, ProviderError) {
    if let Some(failure) = diagnosed_transport_failure(&error) {
        return failure;
    }
    // Preserve the existing behavior of custom clients that return only a message.
    let timed_out = is_timeout_failure(&error, timeout_ms, signal);
    let (error, retryable) = match style {
        PostErrorStyle::Label(_) if timed_out => {
            (timeout_error(style, timeout_ms.expect("checked")), true)
        }
        PostErrorStyle::Label(_) => (ClassifierHttpError::new(error.message), false),
        PostErrorStyle::OpenAi => {
            let message = if timed_out {
                "Request timed out."
            } else {
                "Connection error."
            };
            (ClassifierHttpError::new(message), true)
        }
    };
    let retry_error = if retryable {
        ProviderError {
            message: error.message.clone(),
            status: None,
            header: None,
        }
    } else {
        provider_error_not_retryable(&error)
    };
    (error, retry_error)
}
