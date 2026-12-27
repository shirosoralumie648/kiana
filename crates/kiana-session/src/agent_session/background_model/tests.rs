use super::*;
use kiana_ai::http::{BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse};
use kiana_ai::types::{Context, Message, ModelCost, UserContent, UserMessage, UserRole};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn json_escaped_len_counts_escape_overhead() {
    assert_eq!(budget::escaped_char_len('"'), 2);
    assert_eq!(budget::escaped_char_len('\\'), 2);
    assert_eq!(budget::escaped_char_len('\n'), 2);
    assert_eq!(budget::escaped_char_len('\u{1}'), 6);
    assert_eq!(budget::escaped_char_len('a'), 1);
    assert_eq!(budget::escaped_char_len('中'), 3);
    assert_eq!(budget::json_escaped_len("a\"b\n"), 6);
}

#[test]
fn truncate_json_string_prefix_respects_escaped_budget() {
    assert_eq!(budget::truncate_json_string_prefix("abcd", 3), "abc");
    assert_eq!(budget::truncate_json_string_prefix("\"\"", 3), "\"");
    assert_eq!(budget::truncate_json_string_prefix("ab", 10), "ab");
    assert_eq!(budget::truncate_json_string_prefix("中中", 4), "中");
}

#[test]
fn truncate_chars_counts_chars_not_bytes() {
    assert_eq!(budget::truncate_chars("中文abc", 2), "中文");
    assert_eq!(budget::truncate_chars("abc", 10), "abc");
    assert_eq!(budget::truncate_chars("abc", 0), "");
}

#[test]
fn truncate_bytes_keeps_char_boundaries() {
    assert_eq!(budget::truncate_bytes("中文abc", 4), "中");
    assert_eq!(budget::truncate_bytes("abc", 10), "abc");
    assert_eq!(budget::truncate_bytes("abc", 0), "");
    assert_eq!(budget::truncate_bytes("abc", 3), "abc");
}

#[test]
fn context_bytes_measures_serialized_context() {
    let context = Context::default();
    assert!(budget::context_bytes(&context) > 0);
    assert!(budget::context_bytes(&context) < MAX_BACKGROUND_CONTEXT_BYTES);
}

fn sample_usage() -> Usage {
    Usage {
        input: 10,
        output: 5,
        cache_read: 2,
        cache_write: 1,
        ..Default::default()
    }
}

#[test]
fn ledger_tracks_today_usage_and_resets_on_new_date() {
    let usage = sample_usage();
    let mut ledger = ledger::BackgroundUsageLedger::default();
    ledger.record_success(
        "2026-12-27",
        "title",
        "openai",
        "gpt-6-luna",
        &usage,
        0.5,
        100,
    );
    ledger.record_success(
        "2026-12-27",
        "title",
        "openai",
        "gpt-6-luna",
        &usage,
        0.5,
        100,
    );
    let summary = ledger.summary();
    assert_eq!(summary.date, "2026-12-27");
    assert_eq!(summary.requests, 2);
    assert_eq!(summary.successes, 2);
    assert_eq!(summary.failures, 0);
    assert_eq!(summary.models, vec!["openai/gpt-6-luna".to_string()]);
    assert_eq!(summary.total_tokens, 2 * (10 + 5 + 2 + 1));
    assert_eq!(summary.cost_usd, 1.0);
    assert_eq!(summary.duration_ms, 200);
    assert_eq!(summary.tasks.len(), 1);
    assert_eq!(summary.tasks[0].operation, "title");
    assert_eq!(summary.tasks[0].requests, 2);
    assert_eq!(summary.tasks[0].successes, 2);

    ledger.record_success(
        "2026-12-28",
        "title",
        "anthropic",
        "claude-haiku-5-5",
        &usage,
        0.25,
        10,
    );
    let summary = ledger.summary();
    assert_eq!(summary.date, "2026-12-28");
    assert_eq!(summary.requests, 1);
    assert_eq!(
        summary.models,
        vec!["anthropic/claude-haiku-5-5".to_string()]
    );
    assert_eq!(summary.cost_usd, 0.25);
}

#[test]
fn ledger_records_failures_per_operation() {
    let mut ledger = ledger::BackgroundUsageLedger::default();
    ledger.record_failure("2026-12-27", "recap", 50);
    ledger.record_failure("2026-12-27", "recap", 25);
    let summary = ledger.summary();
    assert_eq!(summary.requests, 2);
    assert_eq!(summary.failures, 2);
    assert_eq!(summary.successes, 0);
    assert_eq!(summary.duration_ms, 75);
    assert_eq!(summary.tasks[0].failures, 2);
    assert_eq!(summary.tasks[0].requests, 2);
}

#[test]
fn ledger_round_trips_through_disk() {
    let dir = tempfile::tempdir().unwrap();
    let today = ledger::today();
    let mut ledger = ledger::BackgroundUsageLedger::load(dir.path(), "sess-1");
    ledger.record_success(
        &today,
        "title",
        "openai",
        "gpt-6-luna",
        &sample_usage(),
        0.5,
        100,
    );
    let path = ledger::ledger_path(dir.path(), "sess-1");
    assert!(path.exists(), "ledger file should be written");
    assert!(std::fs::read_to_string(&path).unwrap().contains("sess-1"));

    let reloaded = ledger::BackgroundUsageLedger::load(dir.path(), "sess-1");
    let summary = reloaded.summary();
    assert_eq!(summary.requests, 1);
    assert_eq!(summary.total_tokens, 18);
    assert_eq!(summary.cost_usd, 0.5);
}

#[test]
fn ledger_notice_pending_and_acknowledged_persist() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = ledger::BackgroundUsageLedger::load(dir.path(), "sess-2");
    assert!(!ledger.notice_pending());
    assert!(!ledger.notice_acknowledged());
    ledger.set_notice_pending("后台小任务将使用 fake/x");

    let reloaded = ledger::BackgroundUsageLedger::load(dir.path(), "sess-2");
    assert!(reloaded.notice_pending());
    assert_eq!(reloaded.notice_text(), "后台小任务将使用 fake/x");

    let mut acknowledged = reloaded;
    acknowledged.acknowledge_notice();
    let reloaded = ledger::BackgroundUsageLedger::load(dir.path(), "sess-2");
    assert!(!reloaded.notice_pending());
    assert!(reloaded.notice_acknowledged());
}

#[test]
fn ledger_title_attempt_is_one_shot_across_reload() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = ledger::BackgroundUsageLedger::load(dir.path(), "sess-3");
    assert!(ledger.take_title_attempt());
    assert!(!ledger.take_title_attempt());
    let mut reloaded = ledger::BackgroundUsageLedger::load(dir.path(), "sess-3");
    assert!(!reloaded.take_title_attempt());
    reloaded.release_title_attempt();
    assert!(reloaded.take_title_attempt());
}

#[test]
fn ledger_recap_activity_stamp_persists() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = ledger::BackgroundUsageLedger::load(dir.path(), "sess-4");
    assert_eq!(ledger.last_recap_activity_ms(), 0);
    ledger.set_last_recap_activity_ms(1_700_000_000_000);
    let reloaded = ledger::BackgroundUsageLedger::load(dir.path(), "sess-4");
    assert_eq!(reloaded.last_recap_activity_ms(), 1_700_000_000_000);
}

#[test]
fn cross_session_totals_sums_same_date_sessions_only() {
    let dir = tempfile::tempdir().unwrap();
    let today = ledger::today();
    for (session, requests) in [("sess-a", 2usize), ("sess-b", 1usize)] {
        let mut ledger = ledger::BackgroundUsageLedger::load(dir.path(), session);
        for _ in 0..requests {
            ledger.record_success(
                &today,
                "title",
                "openai",
                "gpt-6-luna",
                &sample_usage(),
                0.5,
                100,
            );
        }
    }
    let totals = ledger::cross_session_totals(dir.path(), &today);
    assert_eq!(totals.sessions, 2);
    assert_eq!(totals.requests, 3);
    assert_eq!(totals.total_tokens, 3 * 18);
    assert_eq!(totals.cost_usd, 1.5);

    let other_day = ledger::cross_session_totals(dir.path(), "1999-01-01");
    assert_eq!(other_day.sessions, 0);
    assert_eq!(other_day.requests, 0);
}

#[test]
fn safe_session_id_sanitizes_and_builds_ledger_path() {
    assert_eq!(ledger::safe_session_id("a/b c"), "a_b_c");
    assert_eq!(ledger::safe_session_id(""), "default");
    let dir = std::path::Path::new("/tmp/agent");
    assert_eq!(
        ledger::ledger_path(dir, "a/b"),
        dir.join("background-usage").join("a_b.json")
    );
}

#[test]
fn usage_summary_json_and_line_shape() {
    let summary = ledger::BackgroundUsageSummary {
        date: "2026-12-27".to_string(),
        models: vec!["gpt-6-luna".to_string()],
        requests: 3,
        successes: 2,
        failures: 1,
        input_tokens: 10,
        output_tokens: 5,
        cache_read_tokens: 2,
        cache_write_tokens: 1,
        total_tokens: 18,
        cost_usd: 0.0123,
        duration_ms: 42,
        tasks: vec![ledger::BackgroundTaskUsage {
            operation: "title".to_string(),
            requests: 3,
            successes: 2,
            failures: 1,
            ..Default::default()
        }],
        sessions: 1,
        all_requests: 3,
        all_total_tokens: 18,
        all_cost_usd: 0.0123,
        main_cost_usd: 0.5,
    };
    let value = summary.to_json("auto");
    assert_eq!(value["date"], json!("2026-12-27"));
    assert_eq!(value["setting"], json!("auto"));
    assert_eq!(value["requests"], json!(3));
    assert_eq!(value["successes"], json!(2));
    assert_eq!(value["failures"], json!(1));
    assert_eq!(value["totalTokens"], json!(18));
    assert_eq!(value["costUsd"], json!(0.0123));
    assert_eq!(value["durationMs"], json!(42));
    assert_eq!(value["tasks"][0]["operation"], json!("title"));
    assert_eq!(value["sessions"], json!(1));
    assert_eq!(value["allRequests"], json!(3));
    assert_eq!(value["allTotalTokens"], json!(18));
    assert_eq!(value["allCostUsd"], json!(0.0123));
    assert_eq!(value["mainCostUsd"], json!(0.5));
    let line = summary.line("auto");
    assert!(line.contains("gpt-6-luna"));
    assert!(line.contains("auto"));
    assert!(line.contains("3 requests"));
    assert!(line.contains("2 ok, 1 failed"));
    assert!(line.contains("title 2/3 ok"));
    let empty = ledger::BackgroundUsageSummary::default().line("off");
    assert!(empty.contains("none"));
}

#[test]
fn small_model_ids_are_recognized() {
    assert!(select::is_small_model_id("claude-haiku-5-5"));
    assert!(select::is_small_model_id("claude-haiku-5.5"));
    assert!(select::is_small_model_id("gpt-6-luna"));
    assert!(select::is_small_model_id("Claude-Haiku-5-5"));
    assert!(select::is_small_model_id("bedrock/claude-haiku-5-5"));
    assert!(select::is_small_model_id(
        "openrouter/anthropic/claude-haiku-5.5"
    ));
    assert!(!select::is_small_model_id("claude-haiku-5-5:thinking"));
    assert!(!select::is_small_model_id("claude-haiku-5-5:batch"));
    assert!(!select::is_small_model_id("gpt-6-luna:thinking"));
    assert!(!select::is_small_model_id("gpt-6-luna-fast"));
    assert!(!select::is_small_model_id("claude-haiku-5-5-pro"));
    assert!(!select::is_small_model_id("claude-sonnet-5-6"));
}

#[test]
fn vendor_family_detects_major_families() {
    let anthropic = Model {
        id: "claude-haiku-5-5".to_string(),
        api: "anthropic-messages".to_string(),
        ..Default::default()
    };
    assert_eq!(select::vendor_family(&anthropic), Some("anthropic"));
    let openai = Model {
        id: "gpt-6-luna".to_string(),
        api: "openai-responses".to_string(),
        ..Default::default()
    };
    assert_eq!(select::vendor_family(&openai), Some("openai"));
    let google = Model {
        id: "gemini-2-flash".to_string(),
        api: "google-generative-ai".to_string(),
        ..Default::default()
    };
    assert_eq!(select::vendor_family(&google), Some("google"));
    let unknown = Model {
        id: "mystery-1".to_string(),
        api: "custom".to_string(),
        ..Default::default()
    };
    assert_eq!(select::vendor_family(&unknown), None);
    assert!(select::same_vendor_family(&anthropic, &anthropic));
    assert!(!select::same_vendor_family(&anthropic, &openai));
    assert!(!select::same_vendor_family(&unknown, &unknown));
}

#[test]
fn family_compatible_accepts_explicit_same_provider_same_id_without_vendor_family() {
    let main = Model {
        id: "faux-1".to_string(),
        provider: "faux".to_string(),
        api: "faux:123:abc".to_string(),
        ..Default::default()
    };
    assert_eq!(select::vendor_family(&main), None);
    assert!(select::family_compatible(&main, &main.clone()));
    assert!(!select::same_vendor_family(&main, &main.clone()));
    let other = Model {
        id: "faux-2".to_string(),
        ..main.clone()
    };
    assert!(!select::family_compatible(&main, &other));
    let anthropic = Model {
        id: "claude-haiku-5-5".to_string(),
        api: "anthropic-messages".to_string(),
        ..Default::default()
    };
    let anthropic_main = Model {
        id: "claude-sonnet-5".to_string(),
        api: "anthropic-messages".to_string(),
        ..Default::default()
    };
    assert!(select::family_compatible(&anthropic_main, &anthropic));
}

fn gateway_model(provider: &str, api: &str, id: &str, input: f64, output: f64) -> Model {
    Model {
        id: id.to_string(),
        provider: provider.to_string(),
        api: api.to_string(),
        cost: ModelCost {
            input,
            output,
            ..Default::default()
        },
        context_window: Some(200_000),
        max_tokens: Some(16_384),
        ..Default::default()
    }
}

#[test]
fn auto_pick_keeps_named_small_model_over_cheaper_non_allowlisted_on_gateways() {
    let gateways = [
        (
            "openai",
            "openai-responses",
            "gpt-6-astra",
            "gpt-6-luna",
            "gpt-5-nano",
        ),
        (
            "azure",
            "azure-openai-responses",
            "gpt-6-astra",
            "gpt-6-luna",
            "gpt-5-nano",
        ),
        (
            "openai-codex",
            "openai-codex-responses",
            "gpt-6-astra",
            "gpt-6-luna",
            "gpt-5-nano",
        ),
        (
            "github-copilot",
            "openai-responses",
            "gpt-6-astra",
            "gpt-6-luna",
            "gpt-5-nano",
        ),
        (
            "cloudflare-ai-gateway",
            "openai-responses",
            "gpt-6-astra",
            "gpt-6-luna",
            "gpt-5-nano",
        ),
        (
            "radius",
            "kiana-messages",
            "gpt-6-astra",
            "gpt-6-luna",
            "gpt-5-nano",
        ),
        (
            "amazon-bedrock",
            "bedrock-converse-stream",
            "openai.gpt-6-astra",
            "openai.gpt-6-luna",
            "gpt-5-nano",
        ),
    ];
    for (provider, api, main_id, luna_id, nano_id) in gateways {
        let main = gateway_model(provider, api, main_id, 10.0, 50.0);
        let candidates = vec![
            gateway_model(provider, api, nano_id, 0.05, 0.4),
            gateway_model(provider, api, luna_id, 0.1, 0.5),
        ];
        let picked = select::pick_auto_candidate(&main, &candidates)
            .unwrap_or_else(|| panic!("{provider}: no candidate"));
        assert_eq!(picked.id, luna_id, "{provider}");
    }
}

#[test]
fn auto_pick_isolates_vendor_families_on_gateways() {
    let gateways = [
        (
            "github-copilot",
            "anthropic-messages",
            "claude-sonnet-5",
            "claude-haiku-5.5",
        ),
        (
            "cloudflare-ai-gateway",
            "anthropic-messages",
            "claude-sonnet-5",
            "claude-haiku-5-5",
        ),
        (
            "radius",
            "kiana-messages",
            "claude-sonnet-5",
            "claude-haiku-5-5",
        ),
        (
            "amazon-bedrock",
            "bedrock-converse-stream",
            "anthropic.claude-sonnet-5",
            "anthropic.claude-haiku-5-5",
        ),
    ];
    for (provider, api, main_id, haiku_id) in gateways {
        let main = gateway_model(provider, api, main_id, 2.0, 10.0);
        let gpt = gateway_model(provider, api, "gpt-6-luna", 0.1, 0.5);
        let haiku = gateway_model(provider, api, haiku_id, 0.1, 0.5);
        let picked = select::pick_auto_candidate(&main, &[gpt.clone(), haiku.clone()])
            .unwrap_or_else(|| panic!("{provider}: no candidate"));
        assert_eq!(picked.id, haiku_id, "{provider}");
        assert!(
            select::pick_auto_candidate(&main, &[gpt.clone()]).is_none(),
            "{provider}: Claude main must not pick a GPT model"
        );
        let gpt_main = gateway_model(provider, api, "gpt-6-astra", 10.0, 50.0);
        let picked = select::pick_auto_candidate(&gpt_main, &[haiku.clone(), gpt.clone()])
            .unwrap_or_else(|| panic!("{provider}: no candidate"));
        assert_eq!(picked.id, gpt.id, "{provider}");
        assert!(
            select::pick_auto_candidate(&gpt_main, &[haiku]).is_none(),
            "{provider}: OpenAI main must not pick a Claude model"
        );
    }
}

#[test]
fn custom_fetch_whitelist_matches_supported_apis() {
    for api in [
        "anthropic-messages",
        "openai-responses",
        "azure-openai-responses",
        "openai-completions",
        "openai-codex-responses",
        "bedrock-converse-stream",
        "kiana-messages",
    ] {
        let model = Model {
            api: api.to_string(),
            ..Default::default()
        };
        assert!(select::supports_custom_fetch(&model), "{api}");
    }
    for api in [
        "google-generative-ai",
        "google-vertex",
        "mistral-conversations",
        "custom",
    ] {
        let model = Model {
            api: api.to_string(),
            ..Default::default()
        };
        assert!(!select::supports_custom_fetch(&model), "{api}");
    }
    for api in ["faux", "faux:123:abc"] {
        let model = Model {
            api: api.to_string(),
            ..Default::default()
        };
        assert!(select::supports_custom_fetch(&model), "{api}");
    }
}

#[test]
fn clean_title_trims_prefix_quotes_and_punctuation() {
    assert_eq!(
        tasks::clean_title("Title: Fix the bug.\n"),
        Some("Fix the bug".to_string())
    );
    assert_eq!(
        tasks::clean_title("  \"Add tests\"  "),
        Some("Add tests".to_string())
    );
    assert_eq!(
        tasks::clean_title("「中文标题」"),
        Some("中文标题".to_string())
    );
    assert_eq!(tasks::clean_title(""), None);
    assert_eq!(tasks::clean_title("\n  \n"), None);
    assert_eq!(tasks::clean_title("   ...   "), None);
    let long = "a".repeat(100);
    assert_eq!(
        tasks::clean_title(&long).map(|text| text.chars().count()),
        Some(60)
    );
}

#[test]
fn should_recap_needs_long_idle_and_three_user_messages() {
    assert_eq!(RECAP_IDLE_MS, 30 * 60 * 1000);
    assert_eq!(RECAP_MIN_USER_MESSAGES, 3);
    assert!(tasks::should_recap(
        1_000,
        1_000 + RECAP_IDLE_MS,
        RECAP_MIN_USER_MESSAGES
    ));
    assert!(!tasks::should_recap(
        1_000,
        1_000 + RECAP_IDLE_MS - 1,
        RECAP_MIN_USER_MESSAGES
    ));
    assert!(!tasks::should_recap(
        1_000,
        1_000 + RECAP_IDLE_MS,
        RECAP_MIN_USER_MESSAGES - 1
    ));
}

#[test]
fn clean_recap_strips_control_chars_and_caps_length() {
    assert_eq!(tasks::clean_recap("  好的。\x07  "), "好的。");
    assert_eq!(tasks::clean_recap("\x00\x01"), "");
    assert_eq!(tasks::clean_recap("a\nb"), "a\nb");
    let long = "a".repeat(700);
    assert_eq!(tasks::clean_recap(&long).chars().count(), 600);
}

#[test]
fn retryable_statuses_cover_timeouts_and_rate_limits() {
    for status in [408, 409, 425, 429, 500, 503, 599] {
        assert!(client::is_retryable_status(status), "{status}");
    }
    for status in [200, 400, 401, 404, 422, 499] {
        assert!(!client::is_retryable_status(status), "{status}");
    }
}

#[test]
fn request_tracker_defaults_to_not_retryable_and_resets() {
    let tracker = client::RequestTracker::default();
    assert!(!tracker.retryable());
    tracker.mark_too_large();
    assert!(!tracker.retryable());
    tracker.reset();
    assert!(!tracker.retryable());
}

struct CountingClient {
    calls: Arc<AtomicUsize>,
}

impl HttpClient for CountingClient {
    fn execute<'a>(
        &'a self,
        _request: HttpRequest,
        _signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(HttpError::new("inner called")) })
    }
}

#[tokio::test]
async fn size_limited_client_rejects_bodies_over_the_limit() {
    let calls = Arc::new(AtomicUsize::new(0));
    let inner: SharedHttpClient = Arc::new(CountingClient {
        calls: Arc::clone(&calls),
    });
    let tracker = Arc::new(client::RequestTracker::default());
    let limited = client::SizeLimitedHttpClient::new(
        inner,
        MAX_BACKGROUND_REQUEST_BYTES,
        Arc::clone(&tracker),
    );
    let request = HttpRequest {
        body: Some(vec![b'x'; MAX_BACKGROUND_REQUEST_BYTES + 1]),
        ..Default::default()
    };
    let error = limited.execute(request, None).await.err().unwrap();
    assert!(error.message.contains("exceeds"), "{}", error.message);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!tracker.retryable());
}

#[tokio::test]
async fn size_limited_client_passes_bodies_within_the_limit() {
    let calls = Arc::new(AtomicUsize::new(0));
    let inner: SharedHttpClient = Arc::new(CountingClient {
        calls: Arc::clone(&calls),
    });
    let tracker = Arc::new(client::RequestTracker::default());
    let limited = client::SizeLimitedHttpClient::new(
        inner,
        MAX_BACKGROUND_REQUEST_BYTES,
        Arc::clone(&tracker),
    );
    let request = HttpRequest {
        body: Some(vec![b'x'; MAX_BACKGROUND_REQUEST_BYTES]),
        ..Default::default()
    };
    let error = limited.execute(request, None).await.err().unwrap();
    assert_eq!(error.message, "inner called");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn vendor_family_reads_openai_api_prefixes() {
    for api in [
        "openai-responses",
        "azure-openai-responses",
        "openai-completions",
        "openai-codex-responses",
    ] {
        let model = Model {
            id: "mystery-1".to_string(),
            api: api.to_string(),
            ..Default::default()
        };
        assert_eq!(select::vendor_family(&model), Some("openai"), "{api}");
    }
    let anthropic = Model {
        id: "claude-haiku-5-5".to_string(),
        api: "anthropic-messages".to_string(),
        ..Default::default()
    };
    let openai = Model {
        id: "gpt-6-luna".to_string(),
        api: "openai-responses".to_string(),
        ..Default::default()
    };
    assert!(!select::same_vendor_family(&openai, &anthropic));
}

#[test]
fn title_user_message_stays_within_context_budget() {
    let huge = "中".repeat(20_000);
    let message = tasks::title_user_message(&huge);
    assert!(budget::json_escaped_len(&message) + 512 <= MAX_BACKGROUND_CONTEXT_BYTES);
    let context = Context {
        system_prompt: None,
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(message.clone()),
            timestamp: 0,
        })],
        tools: None,
    };
    assert!(budget::context_bytes(&context) <= MAX_BACKGROUND_CONTEXT_BYTES);
    let small = tasks::title_user_message("hello world");
    assert!(small.contains("hello world"));
}

struct FauxKeyAuth;

#[async_trait::async_trait]
impl kiana_ai::auth::types::ApiKeyAuth for FauxKeyAuth {
    fn name(&self) -> &str {
        "faux"
    }

    async fn resolve(
        &self,
        _input: kiana_ai::auth::types::ApiKeyAuthInput<'_>,
    ) -> Result<Option<kiana_ai::auth::types::AuthResult>, kiana_ai::auth::types::AuthError> {
        Ok(Some(kiana_ai::auth::types::AuthResult::new(
            kiana_ai::auth::types::ModelAuth {
                api_key: Some("faux-key".to_string()),
                ..Default::default()
            },
        )))
    }
}

#[tokio::test]
async fn select_background_model_off_returns_none_when_auto_has_a_candidate() {
    use kiana_ai::auth::types::ProviderAuth;
    use kiana_ai::models::provider::{CreateProviderOptions, ProviderApiImpl, create_provider};
    use kiana_ai::providers::faux::{
        FauxModelDefinition, RegisterFauxProviderOptions, create_faux_core,
    };
    use kiana_ai::types::AnyModel;
    use kiana_config::auth::storage::{AuthStorage, auth_data_from_value};
    use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};

    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(auth_data_from_value(
            json!({"faux": {"type": "api_key", "key": "faux-key"}}),
        )))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .expect("model runtime");
    let faux = create_faux_core(RegisterFauxProviderOptions {
        provider: Some("faux".to_string()),
        models: Some(vec![
            FauxModelDefinition {
                id: "claude-sonnet-5".to_string(),
                cost: Some(ModelCost {
                    input: 3.0,
                    output: 15.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
            FauxModelDefinition {
                id: "claude-haiku-5-5".to_string(),
                cost: Some(ModelCost {
                    input: 0.5,
                    output: 1.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
        ]),
        ..Default::default()
    });
    let models = faux.models().to_vec();
    let main = models.first().cloned().expect("main model");
    let provider = create_provider(CreateProviderOptions {
        id: main.provider.clone(),
        name: Some("faux".to_string()),
        base_url: Some(main.base_url.clone()),
        headers: None,
        auth: ProviderAuth {
            api_key: Some(Arc::new(FauxKeyAuth)),
            oauth: None,
        },
        models: models.iter().cloned().map(AnyModel::Chat).collect(),
        fetch_models: None,
        filter_models: None,
        filter_all_models: None,
        api: Some(ProviderApiImpl::Single(Arc::new(faux.clone()))),
        images: None,
        classifiers: None,
    })
    .expect("faux provider");
    runtime
        .register_native_provider(provider)
        .expect("register native provider");
    for _ in 0..200 {
        let _ = runtime
            .refresh(kiana_ai::models::ModelsRefreshOptions {
                allow_network: Some(false),
                ..Default::default()
            })
            .await;
        if runtime.has_configured_auth(main.provider.as_str()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    assert!(
        runtime.has_configured_auth(main.provider.as_str()),
        "faux provider must be configured"
    );

    assert!(
        select::select_background_model(&runtime, &BackgroundModelSetting::Auto, Some(&main))
            .is_some(),
        "auto must find the same-vendor small model candidate"
    );
    assert_eq!(
        select::select_background_model(&runtime, &BackgroundModelSetting::Off, Some(&main)),
        None
    );
}
