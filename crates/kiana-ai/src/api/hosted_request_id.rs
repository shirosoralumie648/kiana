//! Correlate a hosted model failure with the backend request log. Observe only
//! response headers, before a body reader or an adapter can discard them.
use std::sync::{Arc, Mutex};

use crate::http::{BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, SharedHttpClient};
use crate::types::{Model, OnResponseFn, ProviderResponse, StreamOptions};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(super) struct HostedFailure(Option<Arc<Mutex<Option<Response>>>>);

struct Response {
    status: Option<u16>,
    request_id: Option<String>,
    quota: Option<QuotaWindow>,
}

struct QuotaWindow {
    name: &'static str,
    reset_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl QuotaWindow {
    fn parse(response: &ProviderResponse) -> Option<Self> {
        if response.status != 429 {
            return None;
        }
        let name = match single_header(response, "x-kiana-quota-notice")? {
            "daily" => "daily",
            "five_hour" => "five-hour",
            "weekly" => "weekly",
            "monthly" => "monthly",
            _ => return None,
        };
        let reset_at = single_header(response, "x-kiana-quota-reset-at")
            .and_then(|value| {
                (value.len() == 13 && value.bytes().all(|byte| byte.is_ascii_digit()))
                    .then(|| value.parse::<i64>().ok())
                    .flatten()
            })
            .and_then(chrono::DateTime::from_timestamp_millis);
        Some(Self { name, reset_at })
    }
}
impl HostedFailure {
    // The hosted registry uses the reserved provider name and placeholder to
    // select a pinned Device transport. Never wrap upstream gateway routing.
    pub(super) fn bind(model: &Model, options: &mut StreamOptions) -> Self {
        let mut tracking = Self::default();
        if let Some(transport) = &mut options.fetch {
            tracking = Self::wrap(
                model.provider.as_str(),
                options.api_key.as_deref(),
                options.upstream_gateway.is_none(),
                transport,
                None,
            );
        }
        tracking
    }

    pub(super) fn wrap(
        provider: &str,
        api_key: Option<&str>,
        direct: bool,
        transport: &mut SharedHttpClient,
        on_headers: Option<(OnResponseFn, Model)>,
    ) -> Self {
        if provider != "kiana" || api_key != Some("kiana-device-session") || !direct {
            return Self::default();
        }
        let response = Arc::new(Mutex::new(None));
        *transport = Arc::new(TrackingHttpClient {
            inner: transport.clone(),
            on_headers,
            response: response.clone(),
        });
        Self(Some(response))
    }

    pub(super) fn message_with_retry(
        &self,
        fallback: String,
        aborted: bool,
        retry: Option<crate::utils::provider_retry::RateLimitRetry>,
    ) -> String {
        let mut message = self.message(fallback, aborted);
        if !aborted
            && let Some(hint) = retry
            && !self.0.as_ref().is_some_and(|response| {
                response
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .as_ref()
                    .is_some_and(|response| response.quota.is_some())
            })
        {
            hint.append_retry_message(&mut message);
        }
        message
    }

    pub(super) fn message(&self, fallback: String, aborted: bool) -> String {
        let Some(response) = &self.0 else {
            return fallback;
        };
        let response = response
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut message = if aborted {
            "Kiana Cloud request was interrupted".to_owned()
        } else if let Some(response) = &*response {
            match response.status {
                Some(200..=299) => "Kiana Cloud response stream did not complete".to_owned(),
                Some(status) => format!("Kiana Cloud request failed (HTTP {status})"),
                None => "Kiana Cloud did not return an HTTP response".to_owned(),
            }
        } else {
            return fallback;
        };
        if !aborted && let Some(quota) = response.as_ref().and_then(|r| r.quota.as_ref()) {
            message = format!("Kiana Cloud {} quota reached (HTTP 429)", quota.name);
            if let Some(reset_at) = quota.reset_at {
                message.push_str(&format!("\nQuota resets at {}", reset_at.to_rfc3339()));
            }
            message.push_str("\nYou can switch to your own provider with /model.");
        }
        if let Some(id) = response
            .as_ref()
            .and_then(|response| response.request_id.as_deref())
        {
            message.push_str("\nKiana request ID: ");
            message.push_str(id);
        }
        message
    }
}

struct TrackingHttpClient {
    inner: SharedHttpClient,
    // The pinned Google adapter only receives the body from request_stream.
    // The other adapters already fire their own on_response callbacks.
    on_headers: Option<(OnResponseFn, Model)>,
    response: Arc<Mutex<Option<Response>>>,
}

impl HttpClient for TrackingHttpClient {
    fn execute_model<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        self.execute(request, signal)
    }

    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            let result = self.inner.execute_model(request, signal).await;
            if result.as_ref().is_err_and(|error| {
                error.kind() == Some(crate::http::TransportErrorKind::ModelDispatchBlocked)
            }) {
                return result;
            }
            if let (Some((callback, model)), Ok(reply)) = (&self.on_headers, &result)
                && (200..300).contains(&reply.response.status)
            {
                callback(reply.response.clone(), model);
            }
            let observed = result.as_ref().map_or(
                Response {
                    status: None,
                    request_id: None,
                    quota: None,
                },
                |response| Response {
                    status: Some(response.response.status),
                    request_id: request_id(&response.response).map(str::to_owned),
                    quota: QuotaWindow::parse(&response.response),
                },
            );
            *self
                .response
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(observed);
            result
        })
    }
}

fn single_header<'a>(response: &'a ProviderResponse, header: &str) -> Option<&'a str> {
    let mut values = response
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(header))
        .map(|(_, value)| value.as_str());
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

fn request_id(response: &ProviderResponse) -> Option<&str> {
    let value = single_header(response, "x-kiana-request-id")?;
    // 32 bytes in canonical base64url without padding. The last character's
    // two padding bits must be zero. Folded duplicates do not pass validation.
    if value.len() != 43
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || !value
            .as_bytes()
            .last()
            .is_some_and(|b| b"AEIMQUYcgkosw048".contains(b))
    {
        return None;
    }
    Some(value)
}
