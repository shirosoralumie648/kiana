//! Session-local fast mode controls and recovery for failed fast requests.

use std::time::Duration;

use kiana_ai::api::fast_mode::{FastModeRateLimitAction, is_fast_mode_not_enabled_error};
pub(super) use kiana_ai::api::fast_mode::{FastModeRuntime, model_supports_fast_mode};
pub use kiana_ai::api::fast_mode::{FastModeState, FastModeUnavailableReason};
use kiana_ai::http::reqwest_client::ReqwestHttpClient;
use kiana_ai::http::{
    BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, SharedHttpClient,
};
use kiana_ai::types::ProviderResponse;
use kiana_core::http_dispatcher::http_idle_read_timeout;

use super::*;

const ACCOUNT_DISABLED: &str = "Fast mode is not enabled for this account";

tokio::task_local! {
    pub(super) static INTERNAL_REQUEST: ();
    // Cache warming gets its own transport and cannot overwrite the main attempt's response.
    pub(crate) static ORIGINAL_FAST_MODE_FETCH: Option<SharedHttpClient>;
}

impl AgentSession {
    /// The model whose fast mode state is visible, including a turn-local fallback.
    pub fn fast_mode_model(&self) -> Option<Model> {
        self.core.fast_mode_model()
    }

    pub fn fast_mode_state(&self) -> FastModeState {
        let model = self.fast_mode_model();
        lock(&self.core.fast_mode).state(model.as_ref())
    }

    pub fn fast_mode_unavailable_reason(&self) -> Option<FastModeUnavailableReason> {
        let model = self.fast_mode_model();
        lock(&self.core.fast_mode).unavailable_reason(model.as_ref())
    }

    pub fn set_fast_mode_enabled(&self, enabled: bool) -> Result<FastModeState, String> {
        let model = self.fast_mode_model();
        lock(&self.core.fast_mode).set_enabled(enabled, model.as_ref())
    }

    pub fn format_fast_mode_status(&self) -> String {
        let model = self.fast_mode_model();
        let runtime = lock(&self.core.fast_mode);
        match runtime.state(model.as_ref()) {
            FastModeState::On => model.map_or_else(
                || "Fast mode: on".into(),
                |model| format!("Fast mode: on ({})", model.name),
            ),
            FastModeState::Off if !model.as_ref().is_some_and(model_supports_fast_mode) => {
                "Fast mode: off (unsupported model)".into()
            }
            FastModeState::Off => format_off_status(model.as_ref()),
            FastModeState::Cooldown { remaining_ms } => {
                format!(
                    "Fast mode: cooldown ({}s remaining)",
                    remaining_ms.div_ceil(1000)
                )
            }
        }
    }
}

fn format_off_status(model: Option<&Model>) -> String {
    match model {
        Some(model) => format!("Fast mode: off ({})", model.name),
        None => "Fast mode: off".into(),
    }
}

pub(super) struct FastModeRequest {
    pub(super) model: Model,
    pub(super) response: Arc<Mutex<Option<ProviderResponse>>>,
}

enum FastModeFailure {
    RateLimit(Option<u64>),
    NotEnabled,
}

impl FastModeRequest {
    fn failure(&self, message: &AssistantMessage) -> Option<FastModeFailure> {
        let error = message.error_message.as_deref()?;
        if message.stop_reason != StopReason::Error {
            return None;
        }
        let response = lock(&self.response);
        let status = response
            .as_ref()
            .map(|response| response.status)
            .filter(|status| (400..=599).contains(status))
            .or_else(|| status_from_text(error));
        if status == Some(429) {
            let retry_after = response
                .as_ref()
                .and_then(|response| {
                    response
                        .headers
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
                })
                .and_then(|(_, value)| seconds_to_ms(value))
                .or_else(|| retry_after_from_text(error));
            Some(FastModeFailure::RateLimit(retry_after))
        } else {
            is_fast_mode_not_enabled_error(status, error).then_some(FastModeFailure::NotEnabled)
        }
    }
}

pub(super) fn wrap_stream(stream: StreamFn, core: Arc<Mutex<Weak<Core>>>) -> StreamFn {
    Arc::new(move |model, context, options| {
        let stream = Arc::clone(&stream);
        let core = lock(&core).clone();
        Box::pin(async move {
            let Some(core) = core.upgrade() else {
                return stream(model, context, options).await;
            };
            if INTERNAL_REQUEST.try_with(|()| ()).is_ok() {
                return stream(model, context, options).await;
            }
            let had_options = options.is_some();
            let mut options = options.unwrap_or_default();
            let response = core.prepare_fast_mode_request(&model, &mut options);
            drop(core);
            let Some(response) = response else {
                return stream(model, context, had_options.then_some(options)).await;
            };
            // Fast errors get to the session before the provider can retry them.
            options.base.max_retries = Some(0);
            let original_fetch = options.base.fetch.clone();
            if matches!(
                model.api.as_str(),
                "anthropic-messages" | "openai-responses"
            ) || original_fetch.is_some()
            {
                let inner = match &original_fetch {
                    Some(fetch) => Arc::clone(fetch),
                    None => fast_http_client()?,
                };
                options.base.fetch = Some(Arc::new(FastModeHttpClient { inner, response }));
            }
            ORIGINAL_FAST_MODE_FETCH
                .scope(original_fetch, stream(model, context, Some(options)))
                .await
        })
    })
}

type CachedHttpClient = Option<(Option<Duration>, SharedHttpClient)>;

// Use the same read timeout and client configuration as ModelRuntime's normal HTTP path.
fn fast_http_client() -> Result<SharedHttpClient, HttpError> {
    static CLIENT: Mutex<CachedHttpClient> = Mutex::new(None);
    let read_timeout = http_idle_read_timeout();
    let mut cache = lock(&CLIENT);
    if let Some((timeout, client)) = cache.as_ref()
        && *timeout == read_timeout
    {
        return Ok(Arc::clone(client));
    }
    let client = ReqwestHttpClient::with_read_timeout(read_timeout)?.shared();
    *cache = Some((read_timeout, Arc::clone(&client)));
    Ok(client)
}

struct FastModeHttpClient {
    inner: SharedHttpClient,
    response: Arc<Mutex<Option<ProviderResponse>>>,
}

impl HttpClient for FastModeHttpClient {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            let result = self.inner.execute(request, signal).await;
            *lock(&self.response) = result.as_ref().ok().map(|value| value.response.clone());
            result
        })
    }
}

impl Core {
    pub(super) fn will_retry_fast_mode(&self, message: &AssistantMessage) -> bool {
        lock(&self.last_fast_mode_request)
            .as_ref()
            .is_some_and(|request| request.failure(message).is_some())
    }

    pub(super) async fn retry_fast_mode_error(
        &self,
        message: &AssistantMessage,
    ) -> Result<Option<bool>, AgentSessionError> {
        let Some(request) = lock(&self.last_fast_mode_request).take() else {
            return Ok(None);
        };
        let delay_ms = match request.failure(message) {
            Some(FastModeFailure::RateLimit(retry_after)) => {
                match lock(&self.fast_mode).handle_rate_limit(retry_after) {
                    FastModeRateLimitAction::RetryFast { delay_ms } => delay_ms,
                    FastModeRateLimitAction::EnterCooldown { .. } => 0,
                }
            }
            Some(FastModeFailure::NotEnabled) => {
                let mut runtime = lock(&self.fast_mode);
                let already_disabled = runtime.unavailable_reason(Some(&request.model))
                    == Some(FastModeUnavailableReason::NotEnabledForAccount);
                runtime.handle_not_enabled_error();
                drop(runtime);
                if !already_disabled {
                    self.emit_fast_mode_warning(ACCOUNT_DISABLED.into());
                }
                0
            }
            None => return Ok(None),
        };

        let failed = AgentMessage::Standard(Message::Assistant(message.clone()));
        let entry = self
            .find_persisted_message_entry_id(&failed)
            .ok_or(AgentSessionError::RecoveryOmissionUnresolved)?;
        self.omit_context_entries([entry])?;
        lock(&self.fallback_turn).overloads = 0;
        if delay_ms > 0 {
            let token = CancellationToken::new();
            *lock(&self.retry_abort) = Some(token.clone());
            if self.agent_run_abort_requested.load(Ordering::SeqCst) {
                token.cancel();
            }
            let cancelled = tokio::select! {
                biased;
                () = token.cancelled() => true,
                () = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
            };
            *lock(&self.retry_abort) = None;
            if cancelled {
                self.finish_cancelled_retry();
                return Ok(Some(false));
            }
        }
        *lock(&self.fast_mode_retry) = Some((request.model, message.thinking_level));
        *lock(&self.failed_response) = Some(message.clone());
        Ok(Some(!self.agent_run_abort_requested.load(Ordering::SeqCst)))
    }

    pub(super) fn emit_fast_mode_warning(&self, message: String) {
        self.emit(AgentSessionEvent::HookNotification {
            message,
            level: "warning".into(),
            hook_event: "fast_mode".into(),
        });
    }
}

fn status_from_text(error: &str) -> Option<u16> {
    let mut prefix = "";
    let normalized = error.to_ascii_lowercase();
    normalized
        .split(|character: char| character.is_whitespace() || "():,{}[]\"=".contains(character))
        .filter(|word| !word.is_empty())
        .find_map(|word| {
            let previous = std::mem::replace(&mut prefix, word);
            if word.len() != 3
                || !(matches!(
                    previous,
                    "" | "error" | "status" | "code" | "statuscode" | "status_code" | "http"
                ) || previous.starts_with("http/"))
            {
                return None;
            }
            word.parse()
                .ok()
                .filter(|status| (400..=599).contains(status))
        })
}

fn retry_after_from_text(error: &str) -> Option<u64> {
    let normalized = error.to_ascii_lowercase();
    ["retry-after", "retry_after"].into_iter().find_map(|name| {
        normalized.match_indices(name).find_map(|(index, _)| {
            if normalized[..index]
                .ends_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return None;
            }
            let value = normalized[index + name.len()..].trim_start();
            let value = value.strip_prefix([':', '='])?.trim_start();
            seconds_to_ms(
                value
                    .split(|c: char| c.is_whitespace() || ",;)}]\"".contains(c))
                    .next()?,
            )
        })
    })
}

fn seconds_to_ms(value: &str) -> Option<u64> {
    let duration = Duration::try_from_secs_f64(value.trim().parse().ok()?).ok()?;
    u64::try_from(duration.as_millis()).ok()
}
