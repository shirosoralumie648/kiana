//! 后台小模型请求：共享 HTTP client、5KB 硬上限、超时与最多重试一次。

use super::*;
use kiana_ai::http::{
    BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, SharedHttpClient,
};
use kiana_ai::types::{
    AssistantContentBlock, CacheRetention, Context, Message, SimpleStreamOptions, StopReason,
    SystemContent, SystemMessage, SystemRole, UserContent, UserMessage, UserRole,
};
use std::sync::atomic::AtomicU16;
use std::time::{Duration, Instant};

pub(super) fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 425 | 429 | 500..=599)
}

#[derive(Default)]
pub(super) struct RequestTracker {
    status: AtomicU16,
    retryable: AtomicBool,
    too_large: AtomicBool,
}

impl RequestTracker {
    pub(super) fn reset(&self) {
        self.status.store(0, Ordering::SeqCst);
        self.retryable.store(false, Ordering::SeqCst);
        self.too_large.store(false, Ordering::SeqCst);
    }

    fn record_response(&self, status: u16) {
        self.status.store(status, Ordering::SeqCst);
    }

    fn record_error(&self, error: &HttpError) {
        if error.is_timeout() {
            self.retryable.store(true, Ordering::SeqCst);
            return;
        }
        if let Some(status) = error.status {
            self.record_response(status);
            return;
        }
        if error.is_retryable() {
            self.retryable.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn retryable(&self) -> bool {
        if self.too_large.load(Ordering::SeqCst) {
            return false;
        }
        let status = self.status.load(Ordering::SeqCst);
        if status != 0 {
            return is_retryable_status(status);
        }
        self.retryable.load(Ordering::SeqCst)
    }

    pub(super) fn mark_too_large(&self) {
        self.too_large.store(true, Ordering::SeqCst);
    }
}

pub(super) struct SizeLimitedHttpClient {
    inner: SharedHttpClient,
    max_bytes: usize,
    tracker: Arc<RequestTracker>,
}

impl SizeLimitedHttpClient {
    pub(super) fn new(
        inner: SharedHttpClient,
        max_bytes: usize,
        tracker: Arc<RequestTracker>,
    ) -> Self {
        Self {
            inner,
            max_bytes,
            tracker,
        }
    }
}

impl HttpClient for SizeLimitedHttpClient {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        let bytes = request.body.as_ref().map_or(0, Vec::len);
        if bytes > self.max_bytes {
            let limit = self.max_bytes;
            self.tracker.mark_too_large();
            return Box::pin(async move {
                Err(HttpError::new(format!(
                    "background request body {bytes} exceeds {limit} bytes"
                )))
            });
        }
        let inner = Arc::clone(&self.inner);
        let tracker = Arc::clone(&self.tracker);
        Box::pin(async move {
            match inner.execute(request, signal).await {
                Ok(response) => {
                    tracker.record_response(response.response.status);
                    Ok(response)
                }
                Err(error) => {
                    tracker.record_error(&error);
                    Err(error)
                }
            }
        })
    }
}

struct CancelOnDrop(CancellationToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

async fn wait_cancel(token: Option<&CancellationToken>) {
    match token {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

pub(super) fn extra_cancelled(token: Option<&CancellationToken>) -> bool {
    token.is_some_and(|token| token.is_cancelled())
}

struct AttemptSuccess {
    text: String,
    usage: Usage,
    cost_usd: f64,
}

impl BackgroundModelService {
    pub(super) async fn complete_text(
        &self,
        operation: &'static str,
        system: Option<&str>,
        user: &str,
        max_tokens: u64,
        extra_cancel: Option<&CancellationToken>,
    ) -> Result<String, BackgroundModelError> {
        if self.is_cancelled() || extra_cancelled(extra_cancel) {
            return Err(BackgroundModelError::Cancelled);
        }
        if matches!(self.setting(), BackgroundModelSetting::Off) {
            return Err(BackgroundModelError::Off);
        }
        let Some(model) = self.resolve_model() else {
            return Err(BackgroundModelError::NoModel);
        };
        let Some(client) = self.http_client() else {
            return Err(BackgroundModelError::Client(
                "no background http client".to_string(),
            ));
        };
        let permit = tokio::select! {
            biased;
            _ = self.cancel.cancelled() => return Err(BackgroundModelError::Cancelled),
            _ = wait_cancel(extra_cancel) => return Err(BackgroundModelError::Cancelled),
            permit = std::future::ready(Arc::clone(&self.permits).try_acquire_owned()) => match permit {
                Ok(permit) => permit,
                Err(_) => return Err(BackgroundModelError::Busy),
            },
        };
        let _permit = permit;
        let tracker = Arc::new(RequestTracker::default());
        let limited: SharedHttpClient = Arc::new(SizeLimitedHttpClient::new(
            client,
            MAX_BACKGROUND_REQUEST_BYTES,
            Arc::clone(&tracker),
        ));
        let started = Instant::now();
        let mut last_error = BackgroundModelError::EmptyResponse;
        let mut attempted = false;
        for attempt in 0..MAX_BACKGROUND_ATTEMPTS {
            if self.is_cancelled() || extra_cancelled(extra_cancel) {
                last_error = BackgroundModelError::Cancelled;
                break;
            }
            attempted = true;
            tracker.reset();
            match self
                .attempt(
                    &model,
                    &limited,
                    &tracker,
                    system,
                    user,
                    max_tokens,
                    extra_cancel,
                )
                .await
            {
                Ok(success) => {
                    if success.text.trim().is_empty() {
                        last_error = BackgroundModelError::EmptyResponse;
                        break;
                    }
                    let duration_ms = started.elapsed().as_millis() as u64;
                    lock(&self.ledger).record_success(
                        &ledger::today(),
                        operation,
                        &model.provider,
                        &model.id,
                        &success.usage,
                        success.cost_usd,
                        duration_ms,
                    );
                    return Ok(success.text);
                }
                Err(error) => {
                    let retryable = error.is_retryable();
                    last_error = error;
                    if !retryable || attempt + 1 >= MAX_BACKGROUND_ATTEMPTS {
                        break;
                    }
                }
            }
        }
        if attempted {
            lock(&self.ledger).record_failure(
                &ledger::today(),
                operation,
                started.elapsed().as_millis() as u64,
            );
        }
        Err(last_error)
    }

    async fn attempt(
        &self,
        model: &Model,
        limited: &SharedHttpClient,
        tracker: &Arc<RequestTracker>,
        system: Option<&str>,
        user: &str,
        max_tokens: u64,
        extra_cancel: Option<&CancellationToken>,
    ) -> Result<AttemptSuccess, BackgroundModelError> {
        let mut messages = Vec::new();
        if let Some(system) = system {
            messages.push(Message::System(SystemMessage {
                role: SystemRole::System,
                content: SystemContent::Text(system.to_string()),
                sections: None,
                tools_added: None,
                tools_removed: None,
                timestamp: 0,
            }));
        }
        messages.push(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(user.to_string()),
            timestamp: 0,
        }));
        let context = Context {
            system_prompt: None,
            messages,
            tools: None,
        };
        let bytes = budget::context_bytes(&context);
        if bytes > MAX_BACKGROUND_CONTEXT_BYTES {
            return Err(BackgroundModelError::TooLarge(bytes));
        }
        self.notify_first_use(model);
        let signal = CancellationToken::new();
        let _guard = CancelOnDrop(signal.clone());
        let mut options = SimpleStreamOptions::default();
        options.base.max_tokens = Some(max_tokens);
        options.base.cache_retention = Some(CacheRetention::None);
        options.base.timeout_ms = Some(BACKGROUND_TIMEOUT_MS);
        options.base.max_retries = Some(0);
        options.base.signal = Some(signal.clone());
        options.base.fetch = Some(Arc::clone(limited));
        let stream = self.runtime.stream_simple(model, &context, options.into());
        let result = tokio::select! {
            biased;
            _ = self.cancel.cancelled() => return Err(BackgroundModelError::Cancelled),
            _ = wait_cancel(extra_cancel) => return Err(BackgroundModelError::Cancelled),
            result = tokio::time::timeout(
                Duration::from_millis(BACKGROUND_TIMEOUT_MS),
                stream.result(),
            ) => result,
        };
        let message = match result {
            Ok(Ok(message)) => message,
            Ok(Err(error)) => {
                return Err(BackgroundModelError::Http {
                    message: error.to_string(),
                    retryable: tracker.retryable(),
                });
            }
            Err(_) => return Err(BackgroundModelError::Timeout),
        };
        if matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
            return Err(BackgroundModelError::Http {
                message: message
                    .error_message
                    .unwrap_or_else(|| "background request stopped".to_string()),
                retryable: tracker.retryable(),
            });
        }
        let mut usage = message.usage.clone();
        let cost = kiana_ai::models::calculate_cost(model, &mut usage);
        let mut text = String::new();
        for block in &message.content {
            if let AssistantContentBlock::Text(block) = block {
                text.push_str(&block.text);
            }
        }
        Ok(AttemptSuccess {
            text,
            usage,
            cost_usd: cost.total,
        })
    }
}
