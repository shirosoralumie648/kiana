#[path = "support/api_anthropic_codex.rs"]
mod harness;

use std::time::Duration;

use harness::{MockHttpClient, MockResponse};
use kiana_ai::api::fast_mode::{
    FAST_MODE_BETA_HEADER, FAST_MODE_COOLDOWN_FLOOR_MS, FAST_MODE_FALLBACK_HOLD_MS,
    FAST_MODE_SHORT_RETRY_THRESHOLD_MS, FastModeRateLimitAction, FastModeRuntime, FastModeState,
    FastModeUnavailableReason, is_fast_mode_not_enabled_error, model_supports_fast_mode,
};
use kiana_ai::api::{anthropic_messages, openai_responses};
use kiana_ai::types::{Model, SimpleStreamOptions, StopReason};
use serde_json::{Value, json};

fn model(compat: Option<Value>) -> Model {
    Model {
        compat,
        ..harness::model("test-model", "anthropic", "https://example.test")
    }
}

fn fast_model() -> Model {
    model(Some(json!({"supportsFastMode": true})))
}

async fn anthropic_request(model: &Model, fast: bool, extra_beta: Option<&str>) -> (Value, String) {
    let mock = MockHttpClient::fixed(MockResponse::sse(concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":",
        "{\"id\":\"msg_test\",\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":",
        "{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    )));
    let mut base = harness::stream_options(mock.clone());
    base.extra.insert("fastMode".into(), json!(fast));
    if let Some(beta) = extra_beta {
        base.headers = Some([("Anthropic-Beta".to_owned(), Some(beta.to_owned()))].into());
    }
    let stream = anthropic_messages::stream_simple(
        model,
        &harness::context(None, vec![]),
        SimpleStreamOptions {
            base,
            ..Default::default()
        },
    )
    .unwrap();
    let result = harness::run_to_result(stream).await;
    assert_eq!(
        result.stop_reason,
        StopReason::Stop,
        "{:?}",
        result.error_message
    );
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let betas = requests[0]
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("anthropic-beta"));
    (
        mock.first_json_body().unwrap(),
        betas.map(|(_, value)| value.clone()).unwrap_or_default(),
    )
}

#[test]
fn fast_mode_gate_requires_compat_flag() {
    let capable = fast_model();
    for compat in [
        None,
        Some(json!({"supportsFastMode": false})),
        Some(json!({"supportsFastMode": "true"})),
    ] {
        let incapable = model(compat);
        assert!(!model_supports_fast_mode(&incapable));
        let mut runtime = FastModeRuntime::new(true, false);
        assert!(!runtime.is_effective_for(&incapable));
        assert_eq!(runtime.state(Some(&incapable)), FastModeState::Off);
        assert_eq!(
            runtime.unavailable_reason(Some(&incapable)),
            Some(FastModeUnavailableReason::ModelDoesNotSupportFastMode)
        );
        assert!(runtime.set_enabled(true, Some(&incapable)).is_err());
        assert!(runtime.is_effective_for(&capable));
    }

    let mut opted_in = FastModeRuntime::new(true, true);
    assert!(opted_in.per_session_opt_in());
    assert_eq!(opted_in.state(Some(&capable)), FastModeState::Off);
    assert_eq!(
        opted_in.set_enabled(true, Some(&capable)).unwrap(),
        FastModeState::On
    );
}

#[tokio::test]
async fn anthropic_body_carries_speed_and_beta() {
    let capable = fast_model();
    let (body, betas) = anthropic_request(&capable, true, None).await;
    assert_eq!(body["speed"], "fast");
    assert!(body.get("betas").is_none());
    assert_eq!(betas, FAST_MODE_BETA_HEADER);

    let custom = format!("custom-beta, {FAST_MODE_BETA_HEADER}, {FAST_MODE_BETA_HEADER}");
    let (body, betas) = anthropic_request(&capable, true, Some(&custom)).await;
    assert_eq!(body["speed"], "fast");
    assert_eq!(betas, format!("custom-beta,{FAST_MODE_BETA_HEADER}"));

    for (model, enabled) in [(&capable, false), (&model(None), true)] {
        let (body, betas) = anthropic_request(model, enabled, Some(FAST_MODE_BETA_HEADER)).await;
        assert!(body.get("speed").is_none());
        assert!(betas.is_empty());
    }

    let options = anthropic_messages::AnthropicOptions {
        fast_mode: Some(true),
        ..Default::default()
    };
    let round_trip =
        anthropic_messages::AnthropicOptions::from_stream_options(options.into_stream_options());
    assert_eq!(round_trip.fast_mode, Some(true));
}

#[tokio::test(start_paused = true)]
async fn rate_limit_enters_cooldown_and_falls_back_to_standard() {
    let model = fast_model();
    let mut runtime = FastModeRuntime::new(true, false);
    let short_delay = FAST_MODE_SHORT_RETRY_THRESHOLD_MS - 1;
    assert_eq!(
        runtime.handle_rate_limit(Some(short_delay)),
        FastModeRateLimitAction::RetryFast {
            delay_ms: short_delay
        }
    );
    assert!(runtime.is_effective_for(&model));

    assert_eq!(
        runtime.handle_rate_limit(Some(FAST_MODE_SHORT_RETRY_THRESHOLD_MS)),
        FastModeRateLimitAction::EnterCooldown {
            cooldown_ms: FAST_MODE_COOLDOWN_FLOOR_MS
        }
    );
    assert_eq!(
        runtime.state(Some(&model)),
        FastModeState::Cooldown {
            remaining_ms: FAST_MODE_COOLDOWN_FLOOR_MS
        }
    );
    let (body, betas) = anthropic_request(&model, runtime.is_effective_for(&model), None).await;
    assert!(body.get("speed").is_none());
    assert!(betas.is_empty());
}

#[tokio::test(start_paused = true)]
async fn cooldown_expires_and_fast_mode_resumes() {
    let model = fast_model();
    let mut runtime = FastModeRuntime::new(true, false);
    let cooldown_ms = FAST_MODE_COOLDOWN_FLOOR_MS + 10_000;
    assert_eq!(
        runtime.handle_rate_limit(Some(cooldown_ms)),
        FastModeRateLimitAction::EnterCooldown { cooldown_ms }
    );
    tokio::time::advance(Duration::from_millis(cooldown_ms - 1)).await;
    assert_eq!(
        runtime.state(Some(&model)),
        FastModeState::Cooldown { remaining_ms: 1 }
    );
    tokio::time::advance(Duration::from_millis(1)).await;
    assert_eq!(runtime.state(Some(&model)), FastModeState::On);
    let (body, betas) = anthropic_request(&model, runtime.is_effective_for(&model), None).await;
    assert_eq!(body["speed"], "fast");
    assert_eq!(betas, FAST_MODE_BETA_HEADER);
}

#[tokio::test(start_paused = true)]
async fn missing_retry_after_uses_hold() {
    let model = fast_model();
    let mut runtime = FastModeRuntime::new(true, false);
    assert_eq!(
        runtime.handle_rate_limit(None),
        FastModeRateLimitAction::EnterCooldown {
            cooldown_ms: FAST_MODE_FALLBACK_HOLD_MS
        }
    );
    assert_eq!(
        runtime.state(Some(&model)),
        FastModeState::Cooldown {
            remaining_ms: FAST_MODE_FALLBACK_HOLD_MS
        }
    );
}

#[test]
fn fast_mode_not_enabled_disables_for_session() {
    let message = "invalid_request_error: Fast mode is not enabled for this account";
    assert!(is_fast_mode_not_enabled_error(Some(400), message));
    assert!(!is_fast_mode_not_enabled_error(Some(429), message));
    assert!(!is_fast_mode_not_enabled_error(None, message));
    assert!(!is_fast_mode_not_enabled_error(
        Some(400),
        "unrelated message"
    ));

    let model = fast_model();
    let mut runtime = FastModeRuntime::new(true, false);
    runtime.handle_not_enabled_error();
    assert_eq!(runtime.state(Some(&model)), FastModeState::Off);
    assert_eq!(
        runtime.unavailable_reason(Some(&model)),
        Some(FastModeUnavailableReason::NotEnabledForAccount)
    );
    assert_eq!(
        runtime.set_enabled(true, Some(&model)).unwrap_err(),
        "Fast mode is not enabled for this account"
    );
    assert!(FastModeRuntime::new(true, false).is_effective_for(&model));
}

#[tokio::test]
async fn openai_responses_maps_fast_mode_to_priority_service_tier() {
    let mut model = fast_model();
    model.api = "openai-responses".into();
    model.provider = "openai".into();
    model.cost.input = 1.0;
    model.cost.output = 1.0;

    for (compat, explicit, expected_tier, expected_multiplier) in [
        (model.compat.clone(), None, Some("priority"), 2.0),
        (model.compat.clone(), Some("flex"), Some("flex"), 0.5),
        (
            Some(json!({"serviceTier": "flex"})),
            None,
            Some("flex"),
            0.5,
        ),
        (None, None, None, 1.0),
    ] {
        model.compat = compat;
        let mock = MockHttpClient::fixed(MockResponse::sse(concat!(
            "data: {\"type\":\"response.completed\",\"sequence_number\":0,",
            "\"response\":{\"id\":\"resp_test\",\"status\":\"completed\",\"output\":[],",
            "\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n",
        )));
        let mut base = harness::stream_options(mock.clone());
        base.extra.insert("fastMode".into(), json!(true));
        if let Some(tier) = explicit {
            base.extra.insert("serviceTier".into(), json!(tier));
        }
        let stream = openai_responses::stream_simple(
            &model,
            &harness::context(None, vec![]),
            SimpleStreamOptions {
                base,
                ..Default::default()
            },
        )
        .unwrap();
        let result = harness::run_to_result(stream).await;
        assert_eq!(
            result.stop_reason,
            StopReason::Stop,
            "{:?}",
            result.error_message
        );
        assert_eq!(
            result.usage.cost.total,
            expected_multiplier * 2.0 / 1_000_000.0
        );
        let body = mock.first_json_body().unwrap();
        assert_eq!(
            body.get("service_tier").and_then(Value::as_str),
            expected_tier
        );
        assert!(body.get("speed").is_none());
        assert!(
            mock.requests()[0]
                .headers
                .iter()
                .all(|(key, _)| !key.eq_ignore_ascii_case("anthropic-beta"))
        );
    }
    assert_eq!(
        openai_responses::get_service_tier_cost_multiplier(&model.id, Some("priority")),
        2.0
    );
}
