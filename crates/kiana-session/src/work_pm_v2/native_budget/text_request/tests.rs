use super::*;
use crate::work_pm_v2::native_budget::RequestBudget;
use kiana_ai::AssistantMessageEventStream;
use kiana_ai::types::{AssistantMessage, ModelCost, StopReason, Usage};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

fn model() -> Model {
    Model {
        provider: "opencode-go".into(),
        api: "openai-completions".into(),
        base_url: "https://opencode.ai/inference/go/openai/v1".into(),
        id: "priced-text".into(),
        context_window: Some(1_000_000),
        max_tokens: Some(131_072),
        cost: ModelCost {
            input: 1.4,
            output: 4.4,
            cache_read: 0.26,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn payload() -> Value {
    json!({"model":"priced-text", "max_tokens":8192, "messages":[
        {"role":"system", "content":"Only review the assigned work."},
        {"role":"user", "content":[{"type":"text","text":"核查折扣。"}]},
        {"role":"assistant", "content":null, "tool_calls":[{"id":"a"}]},
        {"role":"tool", "content":"This is the result.", "tool_call_id":"a"}
    ]})
}

fn budget(limit_usd: f64) -> Admission {
    let ledger = Admission::default();
    ledger.0.lock().unwrap().insert(
        "worker".into(),
        RequestBudget {
            limit_usd,
            admitted_usd: 0.0,
            ..Default::default()
        },
    );
    ledger
}

fn options() -> StreamOptions {
    StreamOptions {
        session_id: Some("worker".into()),
        ..Default::default()
    }
}

fn complete() -> AssistantMessage {
    let model = model();
    AssistantMessage {
        model: model.id,
        api: model.api,
        provider: model.provider,
        stop_reason: StopReason::ToolUse,
        usage: Usage {
            input: 1000,
            output: 100,
            total_tokens: 1100,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn observe_attempts(ledger: &Admission, sent: usize, response: Option<AssistantMessage>) {
    let ticket = Ticket::new("worker", &model());
    let stream = AssistantMessageEventStream::new();
    ledger.observe(ticket.clone(), &stream);
    for _ in 0..sent {
        let sequence = ledger
            .0
            .lock()
            .unwrap()
            .get_mut("worker")
            .unwrap()
            .reserve(0.125)
            .unwrap();
        ticket.sent(sequence, 0.125);
    }
    if let Some(response) = response {
        stream.end(response);
    }
}

#[test]
fn one_matching_complete_response_settles_once_before_readmission_and_at_seal() {
    let ledger = budget(0.13);
    observe_attempts(&ledger, 1, Some(complete()));
    let cost = 0.00184;
    assert!(ledger.admit_request(&model(), &mut options()).is_ok());
    let mut reported = complete();
    reported.usage.cost.total = 0.01;
    observe_attempts(&ledger, 1, Some(reported));
    assert!((ledger.seal("worker").unwrap() - cost - 0.01).abs() < 1e-10);
    assert!((ledger.seal("worker").unwrap() - cost - 0.01).abs() < 1e-10);
    let all = ledger.0.lock().unwrap();
    let stats = &all["worker"].activity;
    assert_eq!((stats.admitted, stats.settled, stats.declined), (2, 2, 0));
    assert_eq!(stats.recent[1].sequence, 2);
    assert_eq!(stats.recent[1].settled_usd, Some(0.01));
}

#[test]
fn tightening_a_running_budget_preserves_spend_and_rechecks_the_next_send() {
    let ledger = budget(1.0);
    observe_attempts(&ledger, 1, Some(complete()));
    ledger.tighten("worker", 0.002);
    ledger.tighten("worker", 1.0);
    let mut all = ledger.0.lock().unwrap();
    let worker = all.get_mut("worker").unwrap();
    worker.settle();
    assert!(worker.reserve(0.001).is_err());
    assert_eq!(worker.activity.declined, 1);
    assert!((worker.admitted_usd - 0.00184).abs() < 1e-10);
    assert!((worker.activity.recent.last().unwrap().available_usd - 0.00016).abs() < 1e-10);
}

#[test]
fn keep_only_recent_attempts_without_resetting_the_aggregate() {
    let ledger = budget(1.0);
    let mut all = ledger.0.lock().unwrap();
    let worker = all.get_mut("worker").unwrap();
    for _ in 0..10 {
        worker.reserve(0.0625).unwrap();
    }
    assert!(worker.reserve(0.5).is_err());
    let stats = &worker.activity;
    assert_eq!((stats.admitted, stats.settled, stats.declined), (10, 0, 1));
    assert_eq!(stats.recent.len(), 8);
    assert_eq!(stats.recent[0].sequence, 4);
    let denied = stats.recent.last().unwrap();
    assert_eq!(denied.state, crate::fleet::RequestState::Declined);
    assert_eq!(denied.available_usd, 0.375);
    assert_eq!(denied.estimate_usd, 0.5);
    assert_eq!(denied.settled_usd, None);
}

#[test]
fn partial_mismatched_ambiguous_or_in_flight_calls_keep_their_full_reservation() {
    for field in [
        "pending",
        "missing",
        "partial",
        "wrong_total",
        "aborted",
        "error",
        "other",
        "retry",
    ] {
        let ledger = budget(1.0);
        let mut response = complete();
        match field {
            "missing" => response.usage = Usage::default(),
            "partial" => response.usage.output = 0,
            "wrong_total" => response.usage.total_tokens += 1,
            "aborted" => response.stop_reason = StopReason::Aborted,
            "error" => response.error_message = Some("lost stream".into()),
            "other" => response.model = "not-this-model".into(),
            _ => {}
        }
        let sent = if field == "retry" { 2 } else { 1 };
        observe_attempts(&ledger, sent, (field != "pending").then_some(response));
        assert_eq!(ledger.seal("worker"), Some(0.125 * sent as f64), "{field}");
    }
}

#[test]
fn a_bounded_request_fits_the_ticket_and_prices_both_tools_and_output() {
    let model = model();
    let quote =
        |value: &Value| price_final_body(&model, &kiana_ai::http::json_body(value), 8192).unwrap();
    let mut body = payload();
    let price = quote(&body);
    assert!(price > 0.04 && price < 0.10);
    body["tools"] = json!([{"description":"a".repeat(50_000)}]);
    let larger = quote(&body);
    assert!(larger > price + 0.13);
    body["max_tokens"] = json!(256);
    assert!(quote(&body) < larger - 0.03);
    body["messages"][1]["content"] = json!([{"type":"image_url","image_url":"data:..."}]);
    assert_eq!(quote(&body), maximum_request_cost(&model, None).unwrap());
    assert!(quote(&body) > 3.0);
}

#[test]
fn payload_hook_cannot_omit_or_raise_a_cap_or_select_multiple_completions() {
    for patch in [
        json!({"n":2}),
        json!({"best_of":4}),
        json!({"model":"other"}),
        json!({"max_tokens":0}),
        json!({"max_tokens":null}),
        json!({"max_tokens":8193}),
        json!({"max_completion_tokens":1}),
        json!({"max_output_tokens":8193}),
        json!({"messages":[]}),
    ] {
        let mut body = payload();
        body.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert!(
            price_final_body(&model(), &kiana_ai::http::json_body(&body), 8192).is_err(),
            "{patch}"
        );
    }
}

#[test]
fn fallback_gateways_and_unmetered_fleet_keep_their_original_contracts() {
    let guard = budget(0.4);
    let mut model = model();
    let mut opts = options();
    assert!(matches!(
        guard.admit_request(&model, &mut opts),
        Ok(Grant::Measured(_))
    ));
    assert_eq!(opts.max_tokens, Some(8192));
    assert!(opts.fetch.is_some());
    let mut opts = options();
    opts.max_tokens = Some(128);
    assert!(matches!(
        guard.admit_request(&model, &mut opts),
        Ok(Grant::Measured(_))
    ));
    assert_eq!(opts.max_tokens, Some(128));

    let mut plain = options();
    plain.session_id = Some("ordinary".into());
    assert!(matches!(
        guard.admit_request(&model, &mut plain),
        Ok(Grant::Unmetered)
    ));
    assert!(plain.fetch.is_none() && plain.max_tokens.is_none());
    model.base_url = "https://example.invalid/v1".into();
    assert!(guard.admit_request(&model, &mut options()).is_err());
}

#[derive(Default)]
struct CountSend(AtomicUsize);

#[test]
fn sealing_releases_only_unissued_funds_and_closes_late_sends() {
    let ledger = budget(2.0);
    {
        let mut all = ledger.0.lock().unwrap();
        let worker = all.get_mut("worker").unwrap();
        worker.reserve(0.26).unwrap();
        worker.reserve(0.24).unwrap();
    }
    assert_eq!(ledger.seal("worker"), Some(0.50));
    assert_eq!(ledger.seal("worker"), Some(0.50));
    assert_eq!(ledger.seal("unknown"), None);
    assert!(
        ledger
            .0
            .lock()
            .unwrap()
            .get_mut("worker")
            .unwrap()
            .reserve(0.01)
            .is_err()
    );
    let declined = budget(0.000_001);
    assert!(declined.reserve("worker", &model(), None).is_err());
    assert_eq!(declined.seal("worker"), Some(0.0));
    let unknown = budget(2.0);
    unknown.reserve("worker", &Model::default(), None).unwrap();
    assert_eq!(unknown.seal("worker"), None);
}

impl HttpClient for CountSend {
    fn execute<'a>(
        &'a self,
        _: HttpRequest,
        _: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Box::pin(async { Err(HttpError::new("No usage reported")) })
    }
}

#[tokio::test]
async fn retries_and_redirected_requests_cannot_spend_the_same_ticket_twice() {
    let model = model();
    let bytes = kiana_ai::http::json_body(&payload());
    let price = price_final_body(&model, &bytes, 8192).unwrap();
    let inner = Arc::new(CountSend::default());
    let request = HttpRequest {
        method: "POST".into(),
        url: format!("{}/chat/completions", model.base_url),
        body: Some(bytes),
        ..Default::default()
    };
    let client = MeteredRequest {
        inner: inner.clone(),
        ticket: Ticket::new("worker", &model),
        output_cap: 8192,
        admission: budget(price),
    };
    let mut redirected = request.clone();
    redirected.url = "https://example.invalid/chat/completions".into();
    assert!(client.execute(redirected, None).await.is_err());
    assert_eq!(inner.0.load(Ordering::Relaxed), 0);
    assert!(client.execute(request.clone(), None).await.is_err());
    assert_eq!(inner.0.load(Ordering::Relaxed), 1);
    assert!(client.execute(request, None).await.is_err());
    assert_eq!(inner.0.load(Ordering::Relaxed), 1);
}

#[test]
fn review_trial_rejects_a_second_attempt_even_when_unpriced() {
    let mut ledger = budget(0.09);
    ledger.1 = true;
    let mut free = model();
    free.cost = Default::default();
    assert!(ledger.admit_request(&free, &mut options()).is_ok());
    assert!(ledger.admit_request(&free, &mut options()).is_err());
    assert!(ledger.seal("worker").is_none());
    let missing = Admission(Default::default(), true);
    assert!(missing.admit_request(&free, &mut options()).is_err());
}
