use super::*;
use kiana_ai::types::{StopReason, TranscriptContext, UsageCost};

fn usage(input: u64, output: u64) -> Usage {
    Usage {
        input,
        output,
        total_tokens: input + output,
        cost: UsageCost {
            total: 0.25,
            ..UsageCost::default()
        },
        ..Usage::default()
    }
}

#[tokio::test]
async fn records_turn_api_tool_compaction_hook_and_startup() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::disabled());
    let root = telemetry.begin_agent_run("kiana").await.expect("root");

    let mut tracker = TurnTracker::new();
    tracker.record_token(false);
    tracker.record_token(true);
    telemetry
        .record_turn(0, &tracker, "toolUse")
        .await
        .expect("turn");

    let chat = telemetry
        .record_api_call(&ApiCallRecord {
            provider: "openai".into(),
            model: "gpt-5".into(),
            response_model: Some("gpt-5-2026".into()),
            duration_ms: 120.0,
            ttft_ms: Some(20.0),
            ttfm_ms: Some(25.0),
            usage: usage(100, 25),
            cost_source: Some("canonical".into()),
            stop_reason: Some("toolUse".into()),
            error_type: None,
            error_message: None,
        })
        .await;
    chat.expect("api call");

    let tool_span = root
        .start_child("tool parent", SpanAttributes::new())
        .await
        .expect("child");
    telemetry.record_sse_event(Some(&tool_span), "delta");
    tool_span.finish().await;
    telemetry
        .record_tool_call(&ToolCallRecord {
            tool_name: "mcp__github__create_issue".into(),
            tool_call_id: "call_1".into(),
            status: ToolStatus::Ok,
            duration_ms: 30.0,
            error_type: None,
        })
        .await
        .expect("tool");
    telemetry
        .record_compaction(&CompactionRecord {
            trigger: "auto".into(),
            duration_ms: 50.0,
            input_tokens: 10_000,
            output_tokens: 2_000,
            outcome: "ok".into(),
        })
        .await
        .expect("compaction");
    telemetry
        .record_hook_run(&HookRunRecord {
            hook_event: "PreToolUse".into(),
            hook_name: Some("lint".into()),
            duration_ms: 5.0,
            outcome: "allow".into(),
        })
        .await
        .expect("hook");
    telemetry
        .record_startup_phase("config", 12.0)
        .await
        .expect("startup");
    root.finish().await;

    let spans = telemetry.recorded_spans().await;
    assert!(spans.len() >= 8, "spans: {spans:?}");
    let chat_span = spans
        .iter()
        .find(|span| span.name == "chat gpt-5")
        .expect("chat span");
    assert_eq!(
        chat_span.attributes.get("gen_ai.usage.input_tokens"),
        Some(&AttributeValue::Number(100.0))
    );
    let tool_span = spans
        .iter()
        .find(|span| span.name == "execute_tool mcp__github__create_issue")
        .expect("tool span");
    assert_eq!(
        tool_span.attributes.get("kiana.tool.kind"),
        Some(&AttributeValue::String("mcp".into()))
    );

    // 指标：工具标签不含工具名，只有 tool.kind 三分类。
    let tool_metrics: Vec<_> = telemetry
        .memory()
        .expect("memory")
        .get_metrics()
        .into_iter()
        .filter(|measurement| measurement.name == names::TOOL_CALLS)
        .collect();
    assert_eq!(tool_metrics.len(), 1);
    assert!(!tool_metrics[0].attributes.contains_key("tool.name"));
    assert_eq!(
        tool_metrics[0].attributes.get("tool.kind"),
        Some(&AttributeValue::String("mcp".into()))
    );
    assert_eq!(
        tool_metrics[0].attributes.get("status"),
        Some(&AttributeValue::String("ok".into()))
    );

    // 捕获关闭：没有任何 gen_ai.input.messages / tool arguments。
    assert!(!spans.iter().any(|span| {
        span.attributes.contains_key("gen_ai.input.messages")
            || span.attributes.contains_key("gen_ai.tool.call.arguments")
    }));
}

#[tokio::test]
async fn content_capture_only_writes_when_enabled() {
    for (capture, expect) in [
        (ContentCapture::disabled(), false),
        (ContentCapture::enabled(), true),
    ] {
        let telemetry = SessionTelemetry::new().with_capture(capture);
        let span = telemetry.begin_agent_run("kiana").await.expect("root");
        telemetry.set_content_attributes(&span, Some("hello prompt"), Some("{\"x\":1}"));
        span.finish().await;
        let spans = telemetry.recorded_spans().await;
        let has_prompt = spans
            .iter()
            .any(|span| span.attributes.contains_key("gen_ai.input.messages"));
        assert_eq!(has_prompt, expect, "capture={capture:?}");
    }
}

#[tokio::test]
async fn error_spans_are_marked_and_still_settled() {
    let telemetry = SessionTelemetry::new();
    let span = telemetry.begin_agent_run("kiana").await.expect("root");
    span.finish_with_error("ProviderError", "boom").await;
    let spans = telemetry.recorded_spans().await;
    assert_eq!(spans.len(), 1);
    assert!(matches!(spans[0].status, SpanStatus::Error { .. }));
}

#[tokio::test]
async fn flush_without_exporter_is_a_noop() {
    let telemetry = SessionTelemetry::new();
    let outcome = telemetry.flush().await;
    assert_eq!(outcome, ExportOutcome::default());
}

#[tokio::test]
async fn drain_flush_consumes_all_signals_once() {
    let exporter = Arc::new(
        OtlpExporter::from_settings_with_env(
            &kiana_telemetry::otel::TelemetrySettings::default(),
            |key| (key == "OTEL_EXPORTER_OTLP_HEADERS").then(|| "invalid header=value".into()),
        )
        .unwrap(),
    );
    let telemetry = SessionTelemetry::new().with_exporter(exporter);
    let root = telemetry.begin_agent_run("test").await.unwrap();
    telemetry.record_counter(names::SESSION_TURNS, 1.0, SpanAttributes::new());
    telemetry.record_log(
        SeverityNumber::Info,
        "INFO",
        "private body",
        SpanAttributes::new(),
    );
    let logs = telemetry.recorded_logs();
    assert!(logs[0].body.is_none());
    assert_eq!(
        logs[0].trace_id,
        telemetry
            .current_trace_context()
            .map(|ctx| ctx.traceparent.trace_id.to_hex())
    );
    assert_eq!(
        logs[0].span_id,
        telemetry
            .current_trace_context()
            .map(|ctx| ctx.traceparent.span_id.to_hex())
    );

    // The first tick consumes metrics/logs while the root is still open.
    assert_eq!(telemetry.flush().await.attempted_requests, 2);
    assert!(telemetry.memory().unwrap().get_metrics().is_empty());
    assert!(telemetry.recorded_logs().is_empty());
    root.finish().await;
    assert_eq!(telemetry.recorded_spans().await.len(), 1);
    telemetry.export_tick().await;
    assert!(telemetry.recorded_spans().await.is_empty());
    assert_eq!(telemetry.flush().await.attempted_requests, 1); // TEL-003 retained ExportFailed metric
}

#[tokio::test]
async fn cancelled_loop_discards_pending_records_on_local_set() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let exporter = Arc::new(
                OtlpExporter::from_settings_with_env(
                    &kiana_telemetry::otel::TelemetrySettings::default(),
                    |_| None,
                )
                .unwrap(),
            );
            let telemetry =
                std::rc::Rc::new(SessionTelemetry::new().with_exporter(exporter.clone()));
            let root = telemetry.begin_agent_run("cancel-test").await.unwrap();
            root.finish().await;
            telemetry.record_log(
                SeverityNumber::Warn,
                "WARN",
                "pending",
                SpanAttributes::new(),
            );
            telemetry.record_counter(names::SESSION_TURNS, 1.0, SpanAttributes::new());
            let cancellation = CancellationToken::new();
            let runner = tokio::task::spawn_local({
                let telemetry = telemetry.clone();
                let cancellation = cancellation.clone();
                async move { telemetry.run_export_loop(&cancellation).await }
            });
            tokio::task::yield_now().await;
            cancellation.cancel();
            tokio::time::timeout(std::time::Duration::from_secs(2), runner)
                .await
                .unwrap()
                .unwrap();

            for signal in OtlpSignal::ALL {
                assert_eq!(exporter.dropped_count(signal, DropReason::Cancelled), 1);
            }
            assert_eq!(exporter.last_export_error(), None);
            assert_eq!(exporter.buffered(), (0, 0, 0));
            assert!(telemetry.recorded_spans().await.is_empty());
            assert!(telemetry.memory().unwrap().get_metrics().is_empty());
            assert!(telemetry.recorded_logs().is_empty());
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn interval_fires_at_configured_period() {
    let settings = kiana_telemetry::otel::TelemetrySettings {
        export_interval_ms: 1_000,
        ..Default::default()
    };
    let exporter = Arc::new(
        OtlpExporter::from_settings_with_env(&settings, |key| {
            (key == "OTEL_EXPORTER_OTLP_HEADERS").then(|| "invalid header=value".into())
        })
        .unwrap(),
    );
    let telemetry = Arc::new(SessionTelemetry::new().with_exporter(exporter));
    telemetry.record_counter(names::SESSION_TURNS, 1.0, SpanAttributes::new());
    let cancellation = CancellationToken::new();
    let runner = tokio::spawn({
        let telemetry = telemetry.clone();
        let cancellation = cancellation.clone();
        async move { telemetry.run_export_loop(&cancellation).await }
    });
    tokio::task::yield_now().await;
    tokio::time::advance(std::time::Duration::from_millis(999)).await;
    assert_eq!(telemetry.memory().unwrap().get_metrics().len(), 1);
    tokio::time::advance(std::time::Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert!(telemetry.memory().unwrap().get_metrics().is_empty());
    cancellation.cancel();
    runner.await.unwrap();
}

#[tokio::test]
async fn session_capture_truncates_spans_and_logs() {
    let telemetry =
        SessionTelemetry::new().with_capture(ContentCapture::from_settings(true, 2, None));
    let root = telemetry.begin_agent_run("capture-test").await.unwrap();
    telemetry.set_content_attributes(&root, Some("🦀🐙🐚"), Some("abcd"));
    telemetry.record_log(
        SeverityNumber::Error,
        "ERROR",
        "🦀🐙🐚",
        SpanAttributes::new(),
    );
    root.finish().await;
    let spans = telemetry.recorded_spans().await;
    assert_eq!(
        spans[0].attributes["gen_ai.input.messages"],
        AttributeValue::String("🦀🐙".into())
    );
    assert_eq!(
        spans[0].attributes["gen_ai.tool.call.arguments"],
        AttributeValue::String("ab".into())
    );
    assert_eq!(
        spans[0].attributes["truncated"],
        AttributeValue::Boolean(true)
    );
    let logs = telemetry.recorded_logs();
    assert_eq!(
        logs[0].body,
        Some(kiana_telemetry::otel::AnyValue::StringValue("🦀🐙".into()))
    );
    assert_eq!(logs[0].severity_number.as_i32(), 17);
    assert!(
        logs[0].attributes.iter().any(|kv| kv.key == "truncated"
            && kv.value == kiana_telemetry::otel::AnyValue::BoolValue(true))
    );
}

#[test]
fn turn_tracker_orders_ttft_and_ttfm() {
    let mut tracker = TurnTracker::new();
    assert_eq!(tracker.ttft_ms(), None);
    tracker.record_token(false);
    let ttft = tracker.ttft_ms().expect("ttft");
    assert!(ttft >= 0.0);
    assert_eq!(tracker.ttfm_ms(), None);
    tracker.record_token(true);
    let ttfm = tracker.ttfm_ms().expect("ttfm");
    assert!(ttfm >= ttft);
    assert!(tracker.elapsed_ms() >= 0.0);
}

#[test]
fn stop_reason_and_usage_helpers_compile() {
    let _ = StopReason::Stop;
    let telemetry = SessionTelemetry::new();
    assert!(!telemetry.capture_content());
    let explicit = SessionTelemetry::new().with_capture(ContentCapture::enabled());
    assert!(explicit.capture_content());
}

#[test]
fn a_custom_context_is_supported() {
    let memory: Arc<dyn TelemetryContext> = Arc::new(InMemoryTelemetryContext::new());
    let telemetry = SessionTelemetry::with_context(memory);
    assert!(telemetry.memory().is_none());
    let _ = telemetry.context();
}

#[tokio::test]
async fn backfill_window_preserves_exact_start_end_and_duration() {
    let telemetry = SessionTelemetry::new();
    telemetry
        .record_compaction_between(
            &CompactionRecord {
                trigger: "manual".into(),
                duration_ms: 250.0,
                input_tokens: 100,
                output_tokens: 20,
                outcome: "ok".into(),
            },
            10_000.0,
            10_250.0,
        )
        .await
        .expect("compaction window");
    let spans = telemetry.recorded_spans().await;
    let span = spans
        .iter()
        .find(|span| span.name == "kiana.session.compaction")
        .expect("compaction span");
    assert!(
        (span.started_ms - 10_000.0).abs() < 0.01,
        "{:?}",
        span.started_ms
    );
    let ended = span.ended_ms;
    assert!((ended - 10_250.0).abs() < 0.01, "{ended}");
}

#[tokio::test]
async fn record_api_and_tool_without_live_span_use_duration_window() {
    let telemetry = SessionTelemetry::new();
    telemetry
        .record_api_call(&ApiCallRecord {
            provider: "openai".into(),
            model: "gpt-5".into(),
            response_model: None,
            duration_ms: 500.0,
            ttft_ms: None,
            ttfm_ms: None,
            usage: Usage::default(),
            cost_source: None,
            stop_reason: Some("stop".into()),
            error_type: None,
            error_message: None,
        })
        .await
        .expect("api");
    telemetry
        .record_tool_call(&ToolCallRecord {
            tool_name: "bash".into(),
            tool_call_id: "c1".into(),
            status: ToolStatus::Ok,
            duration_ms: 300.0,
            error_type: None,
        })
        .await
        .expect("tool");
    let spans = telemetry.recorded_spans().await;
    let chat = spans.iter().find(|s| s.name == "chat gpt-5").expect("chat");
    let tool = spans
        .iter()
        .find(|s| s.name == "execute_tool bash")
        .expect("tool");
    for (span, expected) in [(chat, 500.0), (tool, 300.0)] {
        let len = span.ended_ms - span.started_ms;
        assert!((len - expected).abs() <= 50.0, "{len} vs {expected}");
    }
}

#[tokio::test]
async fn dropped_and_interrupted_spans_are_settled_as_error() {
    let telemetry = SessionTelemetry::new();
    let root = telemetry
        .begin_agent_run("interrupt-test")
        .await
        .expect("root");
    let tool_id = "call-interrupt".to_string();
    telemetry.begin_tool_call(&tool_id, "bash").await;
    drop(
        root.start_child("orphan", SpanAttributes::new())
            .await
            .expect("orphan"),
    );
    telemetry.interrupt_open_spans().await;
    root.finish().await;
    for _ in 0..50 {
        if telemetry
            .recorded_spans()
            .await
            .iter()
            .any(|s| s.name == "orphan")
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let spans = telemetry.recorded_spans().await;
    for name in ["execute_tool bash", "orphan"] {
        let span = spans.iter().find(|s| s.name == name).expect(name);
        assert!(
            matches!(&span.status, SpanStatus::Error { error: Some(err) } if err.name == "interrupted"),
            "{name} status: {:?}",
            span.status
        );
        assert_eq!(
            span.attributes.get("kiana.span.interrupted"),
            Some(&AttributeValue::Boolean(true))
        );
        assert!(span.ended_ms >= span.started_ms);
    }
}

#[tokio::test]
async fn live_model_and_tool_spans_pair_by_start_and_end() {
    let telemetry = SessionTelemetry::new();
    let context = TranscriptContext::from_normalized(kiana_ai::types::Context {
        system_prompt: None,
        messages: Vec::new(),
        tools: None,
    });
    telemetry.begin_api_call(&context, "openai", "gpt-5").await;
    telemetry.begin_tool_call("t1", "read").await;
    telemetry.begin_tool_call("t2", "bash").await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    telemetry
        .finish_tool_call(&ToolCallRecord {
            tool_name: "bash".into(),
            tool_call_id: "t2".into(),
            status: ToolStatus::Ok,
            duration_ms: 20.0,
            error_type: None,
        })
        .await;
    telemetry
        .finish_tool_call(&ToolCallRecord {
            tool_name: "read".into(),
            tool_call_id: "t1".into(),
            status: ToolStatus::Ok,
            duration_ms: 20.0,
            error_type: None,
        })
        .await;
    telemetry
        .finish_api_call(&ApiCallRecord {
            provider: "openai".into(),
            model: "gpt-5".into(),
            response_model: None,
            duration_ms: 20.0,
            ttft_ms: None,
            ttfm_ms: None,
            usage: Usage::default(),
            cost_source: None,
            stop_reason: Some("toolUse".into()),
            error_type: None,
            error_message: None,
        })
        .await;
    let spans = telemetry.recorded_spans().await;
    let find = |name: &str| {
        spans
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name} not settled"))
    };
    let chat = find("chat gpt-5");
    let read = find("execute_tool read");
    let bash = find("execute_tool bash");
    for span in [chat, read, bash] {
        let len = span.ended_ms - span.started_ms;
        assert!(len >= 15.0, "{} too short: {len}", span.name);
    }
    assert!(
        read.started_ms < bash.ended_ms && bash.started_ms < read.ended_ms,
        "parallel tool spans must overlap in time"
    );
}

fn content_context(system_prompt: &str, user_text: &str) -> TranscriptContext {
    kiana_ai::utils::transcript::normalize_context(&kiana_ai::types::Context {
        system_prompt: Some(system_prompt.to_string()),
        messages: vec![kiana_ai::types::Message::User(
            kiana_ai::types::UserMessage {
                role: kiana_ai::types::UserRole::User,
                content: kiana_ai::types::UserContent::Text(user_text.to_string()),
                timestamp: 0,
            },
        )],
        tools: Some(vec![kiana_ai::types::Tool {
            name: "read".into(),
            description: "Read a file".into(),
            parameters: serde_json::json!({"type": "object"}),
            constrained_sampling: None,
        }]),
    })
}

fn text_assistant(text: &str) -> kiana_ai::types::AssistantMessage {
    kiana_ai::types::AssistantMessage {
        content: vec![kiana_ai::types::AssistantContentBlock::Text(
            kiana_ai::types::TextContent {
                kind_text: kiana_ai::types::TextKind::Text,
                text: text.to_string(),
                text_signature: None,
            },
        )],
        ..Default::default()
    }
}

fn api_record() -> ApiCallRecord {
    ApiCallRecord {
        provider: "openai".into(),
        model: "gpt-5".into(),
        response_model: None,
        duration_ms: 10.0,
        ttft_ms: None,
        ttfm_ms: None,
        usage: Usage::default(),
        cost_source: None,
        stop_reason: Some("stop".into()),
        error_type: None,
        error_message: None,
    }
}

fn string_attr<'a>(span: &'a kiana_telemetry::index::StoredSpan, key: &str) -> &'a str {
    match span.attributes.get(key) {
        Some(AttributeValue::String(value)) => value,
        other => panic!("{key} missing or not a string: {other:?}"),
    }
}

#[tokio::test]
async fn content_capture_writes_prompt_messages_tools_and_output() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::enabled());
    let context = content_context("You are Kiana.", "read parser.txt please");
    telemetry.begin_api_call(&context, "openai", "gpt-5").await;
    telemetry
        .finish_api_call_with_assistant(&api_record(), Some(&text_assistant("file says hi")))
        .await;
    let spans = telemetry.recorded_spans().await;
    let chat = spans.iter().find(|s| s.name == "chat gpt-5").expect("chat");
    assert!(string_attr(chat, "gen_ai.system.instructions").contains("You are Kiana."));
    assert_eq!(
        string_attr(chat, "gen_ai.system.instructions.sha256").len(),
        64
    );
    assert!(string_attr(chat, "gen_ai.tool.definitions").contains("\"read\""));
    assert_eq!(
        string_attr(chat, "gen_ai.tool.definitions.sha256").len(),
        64
    );
    let input = string_attr(chat, "gen_ai.input.messages");
    assert!(input.contains("read parser.txt please"), "input: {input}");
    assert!(
        !input.contains("You are Kiana."),
        "system must not repeat in input"
    );
    assert!(string_attr(chat, "gen_ai.output.messages").contains("file says hi"));
    assert!(!chat.attributes.contains_key("truncated"));
}

#[tokio::test]
async fn prompt_and_tools_write_full_text_only_when_changed() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::enabled());
    let first = content_context("prompt v1", "hello");
    telemetry.begin_api_call(&first, "openai", "gpt-5").await;
    telemetry.finish_api_call(&api_record()).await;
    telemetry.begin_api_call(&first, "openai", "gpt-5").await;
    telemetry.finish_api_call(&api_record()).await;
    let changed = content_context("prompt v2", "hello");
    telemetry.begin_api_call(&changed, "openai", "gpt-5").await;
    telemetry.finish_api_call(&api_record()).await;

    let mut chats = telemetry.recorded_spans().await;
    chats.retain(|span| span.name == "chat gpt-5");
    // 三次请求可能落在同一毫秒里，按编号排才是发生的先后。
    chats.sort_by_key(|span| {
        let (_, number) = span.id.rsplit_once(':').expect("scope:number");
        number.parse::<u64>().expect("span number")
    });
    assert_eq!(chats.len(), 3);
    assert!(string_attr(&chats[0], "gen_ai.system.instructions").contains("prompt v1"));
    assert!(chats[0].attributes.contains_key("gen_ai.tool.definitions"));
    // 第二次：系统提示和工具定义都没变，只写哈希。
    assert!(
        !chats[1]
            .attributes
            .contains_key("gen_ai.system.instructions")
    );
    assert!(!chats[1].attributes.contains_key("gen_ai.tool.definitions"));
    assert_eq!(
        string_attr(&chats[1], "gen_ai.system.instructions.sha256"),
        string_attr(&chats[0], "gen_ai.system.instructions.sha256")
    );
    assert_eq!(
        string_attr(&chats[1], "gen_ai.tool.definitions.sha256"),
        string_attr(&chats[0], "gen_ai.tool.definitions.sha256")
    );
    // 第三次：系统提示变了写新全文，工具定义仍只写哈希。
    assert!(string_attr(&chats[2], "gen_ai.system.instructions").contains("prompt v2"));
    assert_ne!(
        string_attr(&chats[2], "gen_ai.system.instructions.sha256"),
        string_attr(&chats[0], "gen_ai.system.instructions.sha256")
    );
    assert!(!chats[2].attributes.contains_key("gen_ai.tool.definitions"));
    assert!(
        chats[2]
            .attributes
            .contains_key("gen_ai.tool.definitions.sha256")
    );
}

#[tokio::test]
async fn tool_content_is_scrubbed_truncated_and_kept_on_failure() {
    let capture = ContentCapture::from_settings(true, 60, None);
    let telemetry = SessionTelemetry::new().with_capture(capture);
    let args = serde_json::json!({"command": "echo sk-abcdef1234567890"});
    telemetry
        .begin_tool_call_with_args("c1", "bash", Some(&args))
        .await;
    let result = serde_json::json!({
        "content": [{"type": "text", "text": "token sk-abcdef1234567890 and more text beyond limit"}],
        "isError": true
    });
    telemetry
        .finish_tool_call_with_result(
            &ToolCallRecord {
                tool_name: "bash".into(),
                tool_call_id: "c1".into(),
                status: ToolStatus::Error,
                duration_ms: 5.0,
                error_type: Some("tool_error".into()),
            },
            Some(&result),
        )
        .await;
    let spans = telemetry.recorded_spans().await;
    let tool = spans
        .iter()
        .find(|s| s.name == "execute_tool bash")
        .expect("tool");
    let arguments = string_attr(tool, "gen_ai.tool.call.arguments");
    assert!(arguments.contains("[REDACTED]"), "arguments: {arguments}");
    assert!(!arguments.contains("sk-abcdef1234567890"));
    let output = string_attr(tool, "gen_ai.tool.call.result");
    assert!(output.contains("[REDACTED]"), "result: {output}");
    assert!(!output.contains("sk-abcdef1234567890"));
    assert!(output.chars().count() <= 60, "result too long: {output}");
    assert_eq!(
        tool.attributes.get("truncated"),
        Some(&AttributeValue::Boolean(true))
    );
}

#[tokio::test]
async fn content_capture_disabled_writes_no_content_or_hashes() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::disabled());
    let context = content_context("secret prompt", "secret user text");
    telemetry.begin_api_call(&context, "openai", "gpt-5").await;
    telemetry
        .finish_api_call_with_assistant(&api_record(), Some(&text_assistant("secret answer")))
        .await;
    telemetry
        .begin_tool_call_with_args(
            "c1",
            "read",
            Some(&serde_json::json!({"path": "secret.txt"})),
        )
        .await;
    telemetry
        .finish_tool_call_with_result(
            &ToolCallRecord {
                tool_name: "read".into(),
                tool_call_id: "c1".into(),
                status: ToolStatus::Ok,
                duration_ms: 5.0,
                error_type: None,
            },
            Some(&serde_json::json!({"content": "secret file body"})),
        )
        .await;
    let spans = telemetry.recorded_spans().await;
    for span in &spans {
        for key in span.attributes.keys() {
            assert!(
                !key.starts_with("gen_ai.input.messages")
                    && !key.starts_with("gen_ai.output.messages")
                    && !key.starts_with("gen_ai.system.instructions")
                    && !key.starts_with("gen_ai.tool.definitions")
                    && !key.starts_with("gen_ai.tool.call.arguments")
                    && !key.starts_with("gen_ai.tool.call.result"),
                "unexpected content key {key} on {}",
                span.name
            );
        }
    }
}

#[tokio::test]
async fn failed_api_call_uses_fixed_error_type_and_scrubs_secret() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::disabled());
    let context = content_context("prompt", "hi");
    telemetry.begin_api_call(&context, "openai", "gpt-5").await;
    let mut record = api_record();
    record.stop_reason = Some("error".into());
    record.error_type = Some("invalid_request".into());
    record.error_message = Some("400 bad request: invalid api key sk-fake-secret-123456".into());
    telemetry
        .finish_api_call_with_assistant(&record, None)
        .await;

    let spans = telemetry.recorded_spans().await;
    let chat = spans.iter().find(|s| s.name == "chat gpt-5").expect("chat");
    assert_eq!(string_attr(chat, "error.type"), "invalid_request");
    let SpanStatus::Error { error: Some(error) } = &chat.status else {
        panic!("expected error status: {:?}", chat.status);
    };
    assert_eq!(error.name, "invalid_request");
    assert!(error.message.contains("[REDACTED]"), "{}", error.message);
    assert!(
        !error.message.contains("sk-fake-secret-123456"),
        "{}",
        error.message
    );
    let dump = format!("{:?}{:?}", spans, telemetry.recorded_logs());
    assert!(!dump.contains("sk-fake-secret-123456"), "{dump}");
}

#[tokio::test]
async fn tool_timeout_blocked_and_aborted_have_distinct_error_types() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::disabled());
    for status in [
        ToolStatus::Timeout,
        ToolStatus::Blocked,
        ToolStatus::Aborted,
    ] {
        telemetry
            .record_tool_call(&ToolCallRecord {
                tool_name: "bash".into(),
                tool_call_id: format!("call-{}", status.as_str()),
                status,
                duration_ms: 5.0,
                error_type: crate::run_collector::tool_status_error_type(status)
                    .map(str::to_string),
            })
            .await
            .expect("tool");
    }
    let spans = telemetry.recorded_spans().await;
    let tools: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "execute_tool bash")
        .collect();
    assert_eq!(tools.len(), 3, "{spans:?}");
    let mut types: Vec<&str> = tools
        .iter()
        .map(|span| string_attr(span, "error.type"))
        .collect();
    types.sort_unstable();
    assert_eq!(types, ["tool_aborted", "tool_blocked", "tool_timeout"]);
    for span in tools {
        let error_type = string_attr(span, "error.type");
        assert!(
            matches!(&span.status, SpanStatus::Error { error: Some(error) } if error.name == error_type),
            "{:?}",
            span.status
        );
    }
}

#[tokio::test]
async fn retry_and_sse_events_attach_to_open_model_span() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::disabled());
    let context = content_context("prompt", "hi");
    telemetry.begin_api_call(&context, "openai", "gpt-5").await;
    telemetry.record_retry_event(&kiana_telemetry::error_class::RetryEvent {
        attempt: 1,
        reason: "rate_limit".into(),
        delay_ms: 100,
        model_switched: false,
    });
    telemetry.record_retry_event(&kiana_telemetry::error_class::RetryEvent {
        attempt: 2,
        reason: "overloaded".into(),
        delay_ms: 250,
        model_switched: true,
    });
    telemetry.record_sse_event_current("text_delta");
    telemetry.finish_api_call(&api_record()).await;

    let spans = telemetry.recorded_spans().await;
    let chat = spans.iter().find(|s| s.name == "chat gpt-5").expect("chat");
    let retries: Vec<_> = chat
        .events
        .iter()
        .filter(|event| event.name == "kiana.api.retry")
        .collect();
    assert_eq!(retries.len(), 2, "{:?}", chat.events);
    assert_eq!(
        retries[0].attributes.get("kiana.retry.attempt"),
        Some(&AttributeValue::Number(1.0))
    );
    assert_eq!(
        retries[0].attributes.get("kiana.retry.reason"),
        Some(&AttributeValue::String("rate_limit".into()))
    );
    assert_eq!(
        retries[0].attributes.get("kiana.retry.delay_ms"),
        Some(&AttributeValue::Number(100.0))
    );
    assert_eq!(
        retries[0].attributes.get("kiana.retry.model_switched"),
        Some(&AttributeValue::Boolean(false))
    );
    assert_eq!(
        retries[1].attributes.get("kiana.retry.attempt"),
        Some(&AttributeValue::Number(2.0))
    );
    assert_eq!(
        retries[1].attributes.get("kiana.retry.reason"),
        Some(&AttributeValue::String("overloaded".into()))
    );
    assert_eq!(
        retries[1].attributes.get("kiana.retry.delay_ms"),
        Some(&AttributeValue::Number(250.0))
    );
    assert_eq!(
        retries[1].attributes.get("kiana.retry.model_switched"),
        Some(&AttributeValue::Boolean(true))
    );
    assert!(
        chat.events
            .iter()
            .any(|event| event.name == "sse.text_delta")
    );
    let retry_metrics: Vec<_> = telemetry
        .memory()
        .expect("memory")
        .get_metrics()
        .into_iter()
        .filter(|measurement| measurement.name == names::API_RETRIES)
        .collect();
    assert_eq!(retry_metrics.len(), 2);
    assert_eq!(
        retry_metrics[0].attributes.get("reason"),
        Some(&AttributeValue::String("rate_limit".into()))
    );
    assert_eq!(
        retry_metrics[0].attributes.get("model_switched"),
        Some(&AttributeValue::String("false".into()))
    );
}

#[tokio::test]
async fn gen_ai_usage_finish_reasons_reasoning_and_ttft_follow_conventions() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::disabled());
    telemetry.set_conversation_id("session-123");
    telemetry.set_work_context("work-7", "run-9");
    let root = telemetry.begin_agent_run("kiana").await.expect("root");
    let turn = telemetry.begin_turn(0, "gpt-5").await.expect("turn");
    let context = TranscriptContext::from_normalized(kiana_ai::types::Context {
        system_prompt: None,
        messages: Vec::new(),
        tools: None,
    });
    telemetry.begin_api_call(&context, "openai", "gpt-5").await;
    telemetry
        .finish_api_call(&ApiCallRecord {
            provider: "openai".into(),
            model: "gpt-5".into(),
            response_model: Some("gpt-5-2026".into()),
            duration_ms: 120.0,
            ttft_ms: Some(20.0),
            ttfm_ms: Some(25.0),
            usage: Usage {
                input: 100,
                output: 25,
                cache_read: 900,
                cache_write: 50,
                cache_write1h: None,
                reasoning: Some(20),
                total_tokens: 1_075,
                cost: UsageCost {
                    total: 0.25,
                    ..UsageCost::default()
                },
                cache_read_evidence: None,
                web_search_requests: 0,
            },
            cost_source: Some("canonical".into()),
            stop_reason: Some("toolUse".into()),
            error_type: None,
            error_message: None,
        })
        .await;
    turn.finish().await;
    root.finish().await;

    let spans = telemetry.recorded_spans().await;
    let chat = spans.iter().find(|s| s.name == "chat gpt-5").expect("chat");
    let attrs = &chat.attributes;
    // 输入 token 含缓存：100（净输入）+ 900（命中）+ 50（写入）。
    assert_eq!(
        attrs.get("gen_ai.usage.input_tokens"),
        Some(&AttributeValue::Number(1_050.0))
    );
    assert_eq!(
        attrs.get("gen_ai.usage.output_tokens"),
        Some(&AttributeValue::Number(25.0))
    );
    assert_eq!(
        attrs.get("gen_ai.usage.cache_read.input_tokens"),
        Some(&AttributeValue::Number(900.0))
    );
    assert_eq!(
        attrs.get("gen_ai.usage.cache_write.input_tokens"),
        Some(&AttributeValue::Number(50.0))
    );
    assert!(!attrs.contains_key("gen_ai.usage.cache_creation.input_tokens"));
    assert_eq!(
        attrs.get("gen_ai.response.finish_reasons"),
        Some(&AttributeValue::StringArray(vec!["toolUse".into()]))
    );
    assert_eq!(
        attrs.get("gen_ai.usage.reasoning.output_tokens"),
        Some(&AttributeValue::Number(20.0))
    );
    // 过渡期保留旧属性；新查询用下方直方图指标。
    assert_eq!(
        attrs.get("kiana.api.ttft_ms"),
        Some(&AttributeValue::Number(20.0))
    );
    assert_eq!(
        attrs.get("gen_ai.conversation.id"),
        Some(&AttributeValue::String("session-123".into()))
    );
    assert_eq!(
        attrs.get("kiana.work.id"),
        Some(&AttributeValue::String("work-7".into()))
    );
    assert_eq!(
        attrs.get("kiana.work.run_id"),
        Some(&AttributeValue::String("run-9".into()))
    );
    assert!(!attrs.contains_key("kiana.conversation.parent_id"));

    // 会话编号与工单编号注入每个 span（根、turn、chat）。
    for span in spans
        .iter()
        .filter(|span| matches!(span.name.as_str(), "invoke_agent kiana" | "chat gpt-5"))
        .chain(
            spans
                .iter()
                .filter(|span| span.name.starts_with("kiana.session.turn")),
        )
    {
        assert_eq!(
            span.attributes.get("gen_ai.conversation.id"),
            Some(&AttributeValue::String("session-123".into())),
            "span {} 缺少会话编号",
            span.name
        );
        assert_eq!(
            span.attributes.get("kiana.work.id"),
            Some(&AttributeValue::String("work-7".into())),
            "span {} 缺少工单编号",
            span.name
        );
    }

    let ttft_metrics: Vec<_> = telemetry
        .memory()
        .expect("memory")
        .get_metrics()
        .into_iter()
        .filter(|measurement| measurement.name == names::GEN_AI_TIME_TO_FIRST_CHUNK)
        .collect();
    assert_eq!(ttft_metrics.len(), 1);
    assert_eq!(ttft_metrics[0].kind, kiana_telemetry::MetricKind::Histogram);
    assert_eq!(ttft_metrics[0].unit.as_deref(), Some("ms"));
    assert_eq!(ttft_metrics[0].value, 20.0);
}

#[tokio::test]
async fn plain_session_does_not_write_work_attributes() {
    let telemetry = SessionTelemetry::new().with_capture(ContentCapture::disabled());
    telemetry.set_conversation_id("plain-session");
    let root = telemetry.begin_agent_run("kiana").await.expect("root");
    root.finish().await;
    let spans = telemetry.recorded_spans().await;
    let root = spans
        .iter()
        .find(|span| span.name == "invoke_agent kiana")
        .expect("root");
    assert_eq!(
        root.attributes.get("gen_ai.conversation.id"),
        Some(&AttributeValue::String("plain-session".into()))
    );
    assert!(!root.attributes.contains_key("kiana.work.id"));
    assert!(!root.attributes.contains_key("kiana.work.run_id"));
    assert!(!root.attributes.contains_key("kiana.conversation.parent_id"));
}

#[tokio::test]
async fn child_telemetry_uses_own_conversation_id_and_joins_parent_trace() {
    let parent = SessionTelemetry::new().with_capture(ContentCapture::disabled());
    parent.set_conversation_id("parent-session");
    let parent_root = parent.begin_agent_run("kiana").await.expect("parent root");
    let parent_turn = parent.begin_turn(0, "gpt-5").await.expect("parent turn");

    let child = parent.child("child-session", "parent-session");
    child.set_work_context("work-7", "run-9");
    let child_root = child.begin_agent_run("kiana").await.expect("child root");
    child_root.finish().await;
    parent_turn.finish().await;
    parent_root.finish().await;

    let spans = parent.recorded_spans().await;
    let turn = spans
        .iter()
        .find(|span| span.name.starts_with("kiana.session.turn"))
        .expect("parent turn span");
    let child_root_span = spans
        .iter()
        .find(|span| {
            span.name == "invoke_agent kiana"
                && span.attributes.get("gen_ai.conversation.id")
                    == Some(&AttributeValue::String("child-session".into()))
        })
        .expect("child root span");
    assert_eq!(
        child_root_span
            .attributes
            .get("kiana.conversation.parent_id"),
        Some(&AttributeValue::String("parent-session".into()))
    );
    assert_eq!(
        child_root_span.attributes.get("gen_ai.conversation.id"),
        Some(&AttributeValue::String("child-session".into()))
    );
    assert_eq!(
        child_root_span.attributes.get("kiana.work.id"),
        Some(&AttributeValue::String("work-7".into()))
    );
    // 子代理 span 挂在父会话当前 turn 下，trace id 相同。
    assert_eq!(child_root_span.parent_id.as_deref(), Some(turn.id.as_str()));
    assert_eq!(child_root_span.trace_id, turn.trace_id);

    // 父会话 span 不写父会话编号。
    assert_eq!(
        turn.attributes.get("gen_ai.conversation.id"),
        Some(&AttributeValue::String("parent-session".into()))
    );
    assert!(!turn.attributes.contains_key("kiana.conversation.parent_id"));
}
