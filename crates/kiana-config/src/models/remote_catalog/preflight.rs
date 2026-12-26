//! An inference probe using the same provider adapters as a normal model turn.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiana_ai::api::simple_options::{
    MIN_ANSWER_TOKENS, clamp_max_tokens_to_context, clamp_thinking_budget_to_answer_room,
    thinking_budget_for_model_level,
};
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::http::{BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse};
use kiana_ai::models::{clamp_thinking_level_with_info, thinking::ThinkingClampReason};
use kiana_ai::types::{
    AssistantMessageEvent, CacheRetention, Context, Message, Model, ModelThinkingLevel, ModelType,
    ProviderResponse, SimpleStreamOptions, StreamOptions, Tool, ToolChoice, UserContent,
    UserMessage,
};
use kiana_ai::utils::transcript::normalize_context;
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::models::runtime::ModelRuntime;

const PROBE_TOOL: &str = "kiana_preflight";
const ANSWER_TOKENS: u64 = 32;

/// Result of a real streaming model probe. Error and warning text is safe for the UI.
#[derive(Debug, Clone, Serialize)]
pub struct PreflightResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub requested_thinking: ModelThinkingLevel,
    pub effective_thinking: ModelThinkingLevel,
    pub clamped: bool,
    pub budget_tokens: Option<u64>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

/// Expected maximum thinking budget for the requested level with a short prompt.
pub fn effective_thinking_budget(model: &Model, requested: ModelThinkingLevel) -> Option<u64> {
    let level = clamp_thinking_level_with_info(model, requested)
        .effective
        .as_reasoning()?;
    let ceiling = clamp_max_tokens_to_context(
        model,
        &normalize_context(&probe_context(false)),
        model.max_tokens.unwrap_or(u64::MAX),
    );
    Some(clamp_thinking_budget_to_answer_room(
        thinking_budget_for_model_level(model, level, None),
        ceiling,
    ))
}

/// Check transport, authentication, streaming, and optional tool calls. Adapter hooks
/// capture sent settings and provider confirmation where available.
pub async fn preflight_model(
    runtime: &ModelRuntime,
    model: &Model,
    requested: ModelThinkingLevel,
    check_tools: bool,
) -> PreflightResult {
    let started = Instant::now();
    let mut result = PreflightResult {
        ok: false,
        latency_ms: 0,
        requested_thinking: requested,
        effective_thinking: ModelThinkingLevel::Off,
        clamped: false,
        budget_tokens: None,
        warnings: Vec::new(),
        error: None,
    };
    if !runtime.model_probes_online() {
        result.error = Some("Network access is disabled".into());
        return result;
    }
    if model.model_type.is_some_and(|kind| kind != ModelType::Chat)
        || runtime
            .get_physical_model(&model.provider, &model.id)
            .is_none()
    {
        result.error = Some("Preflight requires a physical chat model".into());
        return result;
    }
    if !model.base_url.is_empty() {
        let Ok(url) = Url::parse(&model.base_url) else {
            result.error = Some("Provider endpoint must be an HTTP or HTTPS URL".into());
            return result;
        };
        if let Err(reason) = ModelRuntime::ensure_safe_probe_url(&url).await {
            result.error = Some(reason.into());
            return result;
        }
    }
    let planned = clamp_thinking_level_with_info(model, requested);
    if let Some(reason) = planned.reason {
        result.warnings.push(clamp_warning(reason).into());
    }
    let observations = Arc::new(Mutex::new(Observations::default()));
    let Ok(inner_http) = runtime.model_probe_no_redirect_http() else {
        result.error = Some("Unable to initialize HTTP client for preflight".into());
        return result;
    };
    let probe_fetch: Arc<dyn HttpClient> = Arc::new(ProbeHttpClient {
        inner: inner_http,
        observations: Arc::clone(&observations),
        model: model.clone(),
        level: planned.effective,
    });
    let timeout = runtime.model_probe_timeout_ms(&model.provider);
    let cancel = CancellationToken::new();
    let _cancel_on_return = cancel.clone().drop_guard();
    let stream = runtime.stream_preflight(
        model,
        &probe_context(check_tools),
        probe_options(
            model,
            planned.effective,
            check_tools,
            timeout,
            cancel,
            &observations,
            Some(probe_fetch),
        ),
    );
    let stream_result = tokio::time::timeout(
        Duration::from_millis(timeout),
        read_probe_stream(&stream, check_tools, started),
    )
    .await;
    let observations = observations
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    result.latency_ms = elapsed_ms(started);
    match stream_result {
        Ok(Ok(first_packet_ms)) => {
            result.latency_ms = first_packet_ms;
            observe_effort(&mut result, &observations, planned.effective);
        }
        Ok(Err(error)) => result.error = Some(error.message(&observations)),
        Err(_) => result.error = Some("Model preflight timed out".into()),
    }
    result.ok = result.error.is_none();
    result
}

fn clamp_warning(reason: ThinkingClampReason) -> &'static str {
    match reason {
        ThinkingClampReason::UnsupportedLevel => {
            "The model does not support the requested thinking level"
        }
        ThinkingClampReason::ReasoningUnavailable => {
            "The model does not advertise thinking support"
        }
        ThinkingClampReason::MinimumSupportedReasoning => {
            "The requested thinking level cannot be turned off; using the minimum supported thinking level"
        }
    }
}

fn probe_context(check_tools: bool) -> Context {
    let prompt = if check_tools {
        "Call kiana_preflight with an empty argument object."
    } else {
        "Reply with OK."
    };
    Context {
        messages: vec![Message::User(UserMessage {
            role: Default::default(),
            content: UserContent::Text(prompt.into()),
            timestamp: super::now_ms(),
        })],
        tools: check_tools.then(|| {
            vec![Tool {
                name: PROBE_TOOL.into(),
                description: "Verify tool calling without running an action".into(),
                parameters: json!({"type":"object","properties":{},"additionalProperties":false}),
                constrained_sampling: None,
            }]
        }),
        ..Context::default()
    }
}

#[derive(Default)]
struct Observations {
    http_status: Option<u16>,
    blocked_reason: Option<&'static str>,
    sent: Option<WireEffort>,
    reported: Option<ModelThinkingLevel>,
    reported_budget: Option<u64>,
}

struct ProbeHttpClient {
    inner: Arc<dyn HttpClient>,
    observations: Arc<Mutex<Observations>>,
    model: Model,
    level: ModelThinkingLevel,
}

impl HttpClient for ProbeHttpClient {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            let url = Url::parse(&request.url)
                .map_err(|_| HttpError::new("Provider endpoint must be an HTTP or HTTPS URL"))?;
            if let Err(reason) = ModelRuntime::ensure_safe_probe_url(&url).await {
                self.observations
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .blocked_reason = Some(reason);
                return Err(HttpError::new(reason));
            }
            let response = self.inner.execute(request, signal).await?;
            let status = response.response.status;
            record_response_headers(
                &self.observations,
                &response.response,
                &self.model,
                self.level,
            );
            if (300..400).contains(&status) {
                return Err(HttpError::new(
                    "Provider redirected the preflight request; redirects are not allowed",
                )
                .with_response_status(Some(status)));
            }
            Ok(response)
        })
    }
}

fn record_response_headers(
    seen: &Arc<Mutex<Observations>>,
    headers: &ProviderResponse,
    model: &Model,
    level: ModelThinkingLevel,
) {
    let mut response = seen.lock().unwrap_or_else(|error| error.into_inner());
    response.http_status = Some(headers.status);
    for (name, value) in &headers.headers {
        if name.eq_ignore_ascii_case("x-effective-thinking")
            || name.eq_ignore_ascii_case("x-reasoning-effort")
        {
            response.reported = parse_thinking_level(value)
                .or_else(|| thinking_from_wire(value, model, level))
                .or(response.reported);
        }
        if name.eq_ignore_ascii_case("x-thinking-budget-tokens") {
            response.reported_budget = value.parse().ok().or(response.reported_budget);
        }
    }
}

fn record_stream_event(
    seen: &Arc<Mutex<Observations>>,
    event: &Value,
    model: &Model,
    level: ModelThinkingLevel,
) {
    let mut response = seen.lock().unwrap_or_else(|error| error.into_inner());
    let reported = event
        .get("effective_thinking")
        .or_else(|| event.pointer("/response/effective_thinking"));
    if let Some(reported) = reported.and_then(Value::as_str) {
        response.reported = parse_thinking_level(reported)
            .or_else(|| thinking_from_wire(reported, model, level))
            .or(response.reported);
    }
    response.reported_budget = event
        .get("effective_thinking_budget_tokens")
        .and_then(Value::as_u64)
        .or(response.reported_budget);
}

#[derive(Default)]
struct WireEffort {
    level: Option<ModelThinkingLevel>,
    budget: Option<u64>,
}

fn probe_options(
    model: &Model,
    level: ModelThinkingLevel,
    tools: bool,
    timeout: u64,
    cancel: CancellationToken,
    seen: &Arc<Mutex<Observations>>,
    fetch: Option<Arc<dyn HttpClient>>,
) -> SimpleStreamOptions {
    let payload = Arc::clone(seen);
    let response = Arc::clone(seen);
    let events = Arc::clone(seen);
    let max_tokens = effective_thinking_budget(model, level).map_or(ANSWER_TOKENS, |budget| {
        budget.saturating_add(MIN_ANSWER_TOKENS)
    });
    SimpleStreamOptions {
        reasoning: level.as_reasoning(),
        tool_choice: tools.then_some(ToolChoice::Auto),
        base: StreamOptions {
            max_tokens: Some(max_tokens),
            max_retries: Some(0),
            timeout_ms: Some(timeout),
            cache_retention: Some(CacheRetention::None),
            signal: Some(cancel),
            fetch,
            on_payload: Some(Arc::new(move |body, model| {
                payload
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .sent = Some(payload_effort(&body, model, level));
                None
            })),
            on_response: Some(Arc::new(move |headers, model| {
                record_response_headers(&response, &headers, model, level);
            })),
            on_provider_stream_event: Some(Arc::new(move |event, model| {
                record_stream_event(&events, &event, model, level);
            })),
            ..StreamOptions::default()
        },
        ..SimpleStreamOptions::default()
    }
}

fn payload_effort(body: &Value, model: &Model, planned: ModelThinkingLevel) -> WireEffort {
    let effort = [
        "/reasoning_effort",
        "/reasoning/effort",
        "/output_config/effort",
        "/config/thinkingConfig/thinkingLevel",
        "/generationConfig/thinkingConfig/thinkingLevel",
        "/additionalModelRequestFields/output_config/effort",
        "/additionalModelRequestFields/reasoning_effort",
        "/additionalModelRequestFields/reasoning/effort",
        "/thinking",
        "/effort",
    ]
    .into_iter()
    .find_map(|path| body.pointer(path).and_then(Value::as_str));
    let budget_field = model
        .compat
        .as_ref()
        .and_then(|compat| compat.get("thinkingTokenBudgetField"))
        .and_then(Value::as_str);
    let budget = budget_field
        .and_then(|field| body.get(field))
        .and_then(Value::as_u64)
        .or_else(|| {
            [
                "/thinking_token_budget",
                "/thinking/budget_tokens",
                "/config/thinkingConfig/thinkingBudget",
                "/generationConfig/thinkingConfig/thinkingBudget",
                "/additionalModelRequestFields/thinking/budget_tokens",
            ]
            .into_iter()
            .find_map(|path| body.pointer(path).and_then(Value::as_u64))
        });
    let level = effort
        .and_then(|value| thinking_from_wire(value, model, planned))
        .or_else(|| match budget {
            Some(0) => Some(ModelThinkingLevel::Off),
            Some(_) if planned != ModelThinkingLevel::Off => Some(planned),
            _ => None,
        });
    WireEffort { level, budget }
}

fn thinking_from_wire(
    value: &str,
    model: &Model,
    planned: ModelThinkingLevel,
) -> Option<ModelThinkingLevel> {
    let map = model.thinking_level_map.as_ref();
    let matches = |mapped: &Option<String>| {
        mapped
            .as_deref()
            .is_some_and(|mapped| mapped.eq_ignore_ascii_case(value))
    };
    if map.and_then(|map| map.get(&planned)).is_some_and(matches) {
        return Some(planned);
    }
    parse_thinking_level(value).or_else(|| {
        map?.iter()
            .find_map(|(level, mapped)| matches(mapped).then_some(*level))
    })
}

fn parse_thinking_level(value: &str) -> Option<ModelThinkingLevel> {
    let level = match value.to_ascii_lowercase().as_str() {
        "none" | "off" => ModelThinkingLevel::Off,
        "minimal" => ModelThinkingLevel::Minimal,
        "low" => ModelThinkingLevel::Low,
        "medium" => ModelThinkingLevel::Medium,
        "high" => ModelThinkingLevel::High,
        "xhigh" => ModelThinkingLevel::Xhigh,
        "max" => ModelThinkingLevel::Max,
        _ => return None,
    };
    Some(level)
}

fn observe_effort(result: &mut PreflightResult, seen: &Observations, planned: ModelThinkingLevel) {
    let sent = seen.sent.as_ref();
    let sent_level = sent.and_then(|wire| wire.level);
    if let Some(reported) = seen.reported {
        result.effective_thinking = reported;
        if sent_level.unwrap_or(planned) != reported {
            result
                .warnings
                .push("The provider reported a different thinking level".into());
        }
    } else if let Some(sent) = sent_level {
        result.effective_thinking = sent;
        if sent != planned {
            result
                .warnings
                .push("The adapter sent a different thinking level".into());
        }
        if sent != ModelThinkingLevel::Off {
            result.warnings.push("The provider accepted the streamed request without reporting its internal thinking level".into());
        }
    } else if planned != ModelThinkingLevel::Off {
        result.error = Some(
            "The stream succeeded, but the selected adapter did not expose an exact thinking level"
                .into(),
        );
    }
    result.clamped = result.effective_thinking != result.requested_thinking;
    result.budget_tokens = seen.reported_budget.or_else(|| {
        sent.filter(|_| seen.reported.is_none() || seen.reported == sent_level)
            .and_then(|wire| wire.budget)
    });
}

enum ProbeError {
    Request,
    NoStream,
    NoTool,
}

impl ProbeError {
    fn message(&self, observations: &Observations) -> String {
        if let Some(reason) = observations.blocked_reason {
            return reason.into();
        }
        match (self, observations.http_status) {
            (Self::Request, Some(300..=399)) => {
                "Provider redirected the preflight request; redirects are not allowed".into()
            }
            (Self::Request, Some(401 | 403)) => "Provider rejected authentication".into(),
            (Self::Request, Some(status)) if status >= 400 => {
                format!("Provider rejected the preflight with HTTP {status}")
            }
            (Self::Request, _) => {
                "The provider request failed during authentication, connection, or streaming".into()
            }
            (Self::NoStream, _) => {
                "Provider did not return a complete stream with a model packet".into()
            }
            (Self::NoTool, _) => "Provider did not stream a valid preflight tool call".into(),
        }
    }
}

async fn read_probe_stream(
    stream: &AssistantMessageEventStream,
    check_tools: bool,
    started: Instant,
) -> Result<u64, ProbeError> {
    let mut first_packet = None;
    let mut tool_ok = false;
    while let Some(event) = stream.recv().await {
        match event {
            AssistantMessageEvent::TextDelta { .. }
            | AssistantMessageEvent::ThinkingDelta { .. }
            | AssistantMessageEvent::ToolCallStart { .. } => {
                first_packet.get_or_insert_with(|| elapsed_ms(started));
            }
            AssistantMessageEvent::ToolCallEnd { tool_call, .. } => {
                first_packet.get_or_insert_with(|| elapsed_ms(started));
                tool_ok |= tool_call.name == PROBE_TOOL
                    && tool_call.arguments_error.is_none()
                    && tool_call.arguments.is_empty();
            }
            AssistantMessageEvent::Done { .. } if check_tools && !tool_ok => {
                return Err(ProbeError::NoTool);
            }
            AssistantMessageEvent::Done { .. } => return first_packet.ok_or(ProbeError::NoStream),
            AssistantMessageEvent::Error { .. } => return Err(ProbeError::Request),
            _ => {}
        }
    }
    Err(ProbeError::NoStream)
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedStatusHttp(u16);

    impl HttpClient for FixedStatusHttp {
        fn execute<'a>(
            &'a self,
            _request: HttpRequest,
            _signal: Option<&'a CancellationToken>,
        ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
            let status = self.0;
            Box::pin(async move {
                Ok(HttpResponse {
                    response: ProviderResponse {
                        status,
                        headers: Default::default(),
                    },
                    body: Box::pin(futures::stream::empty()),
                })
            })
        }
    }

    #[test]
    fn payload_effort_extracts_google_and_bedrock_thinking_fields() {
        let model = Model {
            reasoning: Some(true),
            ..Model::default()
        };
        let google_level = payload_effort(
            &json!({"config": {"thinkingConfig": {"thinkingLevel": "HIGH"}}}),
            &model,
            ModelThinkingLevel::High,
        );
        assert_eq!(google_level.level, Some(ModelThinkingLevel::High));
        let google_budget = payload_effort(
            &json!({"config": {"thinkingConfig": {"thinkingBudget": 4096}}}),
            &model,
            ModelThinkingLevel::Medium,
        );
        assert_eq!(google_budget.level, Some(ModelThinkingLevel::Medium));
        assert_eq!(google_budget.budget, Some(4096));
        let bedrock_adaptive = payload_effort(
            &json!({"additionalModelRequestFields": {"output_config": {"effort": "max"}}}),
            &model,
            ModelThinkingLevel::Max,
        );
        assert_eq!(bedrock_adaptive.level, Some(ModelThinkingLevel::Max));
        let bedrock_budget = payload_effort(
            &json!({"additionalModelRequestFields": {"thinking": {"type": "enabled", "budget_tokens": 2048}}}),
            &model,
            ModelThinkingLevel::Low,
        );
        assert_eq!(bedrock_budget.level, Some(ModelThinkingLevel::Low));
        assert_eq!(bedrock_budget.budget, Some(2048));
        let bedrock_gpt_oss = payload_effort(
            &json!({"additionalModelRequestFields": {"reasoning_effort": "high"}}),
            &model,
            ModelThinkingLevel::High,
        );
        assert_eq!(bedrock_gpt_oss.level, Some(ModelThinkingLevel::High));
        let bedrock_gpt = payload_effort(
            &json!({"additionalModelRequestFields": {"reasoning": {"effort": "medium"}}}),
            &model,
            ModelThinkingLevel::Medium,
        );
        assert_eq!(bedrock_gpt.level, Some(ModelThinkingLevel::Medium));
    }

    #[tokio::test]
    async fn probe_http_client_blocks_imds_and_redirects_while_allowing_loopback() {
        let observations = Arc::new(Mutex::new(Observations::default()));
        let client = ProbeHttpClient {
            inner: Arc::new(FixedStatusHttp(302)),
            observations: Arc::clone(&observations),
            model: Model::default(),
            level: ModelThinkingLevel::Off,
        };
        let blocked = client
            .execute(
                HttpRequest {
                    method: "POST".into(),
                    url: "http://169.254.169.254/latest/meta-data".into(),
                    ..HttpRequest::default()
                },
                None,
            )
            .await
            .err()
            .expect("IMDS must be blocked");
        assert!(blocked.message.contains("restricted"));
        for url in [
            "http://metadata.google.internal/",
            "http://[::ffff:169.254.169.254]/",
            "http://[fe80::1]/",
            "http://[fd00:ec2::254]/",
            "http://100.100.100.200/",
        ] {
            assert!(
                ModelRuntime::validate_probe_url(&Url::parse(url).unwrap()).is_err(),
                "{url}"
            );
        }
        for url in [
            "http://127.0.0.1:11434/v1",
            "http://localhost:11434/v1",
            "http://[::1]:11434/v1",
        ] {
            assert!(
                ModelRuntime::validate_probe_url(&Url::parse(url).unwrap()).is_ok(),
                "{url}"
            );
        }

        let redirected = client
            .execute(
                HttpRequest {
                    method: "POST".into(),
                    url: "http://127.0.0.1:11434/v1/chat/completions".into(),
                    ..HttpRequest::default()
                },
                None,
            )
            .await
            .err()
            .expect("redirect must be rejected");
        assert!(redirected.message.contains("redirects are not allowed"));
        assert_eq!(observations.lock().unwrap().http_status, Some(302));
    }
}
