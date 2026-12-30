//! 第 9 周：telemetry 父子关系、flush 的 traces/logs/metrics 导出与 bash TRACEPARENT。

use crate::common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::telemetry::{INVALID_HEADER, spawn_collector};
use common::*;
use indexmap::IndexMap;
use kiana_agent_core::SessionTelemetry;
use kiana_agent_core::budget::{BudgetConfig, budget_handle};
use kiana_agent_core::types::StreamFn;
use kiana_ai::event_stream::{AssistantMessageEventStream, create_assistant_message_event_stream};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{AssistantMessageEvent, DoneReason, StopReason};
use kiana_ai::utils::provider_retry::{
    HeaderLookup, ProviderError, ProviderRetryOptions, retry_provider_request,
};
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::PromptOptions;
use kiana_session::subagent::{
    RunId, SubagentRuntimeOptions, SubagentTerminal, WorkId, WorkOptions,
};
use kiana_telemetry::metrics::DropReason;
use kiana_telemetry::names::{
    API_RETRIES, GEN_AI_TIME_TO_FIRST_CHUNK, HOOK_RUNS, SESSION_TURNS, SSE_EVENTS,
    STARTUP_PHASE_DURATION_MS, TURN_TTFM_MS, TURN_TTFT_MS,
};
use kiana_telemetry::otel::{OtlpConfig, OtlpExporter, OtlpProtocol, OtlpSignal};
use kiana_telemetry::{AttributeValue, ContentCapture, MetricKind, SpanStatus};
use serde_json::json;

fn bash_step(command: &str) -> FauxResponseStep {
    let mut args = IndexMap::new();
    args.insert("command".to_string(), json!(command));
    FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
        faux_tool_call("bash", args),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

/// 一轮会话应产生 `invoke_agent` 根 span，turn 与 chat 都是它的后代（不是并列根）。
#[tokio::test]
async fn session_spans_have_a_root_and_nested_children() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            bash_step("echo telemetry"),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("run".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let session_id = harness.session.session_id();
        let memory = telemetry.memory().expect("in-memory telemetry");
        let spans = memory.get_spans();
        for span in &spans {
            // 每个 span 都要带会话编号，OTLP 后端才能按 `gen_ai.conversation.id` 归到同一个会话。
            assert!(
                matches!(
                    span.attributes.get("gen_ai.conversation.id"),
                    Some(AttributeValue::String(id)) if id.as_str() == session_id
                ),
                "span {} missing conversation id: {:?}",
                span.name,
                span.attributes
            );
        }
        let root = spans
            .iter()
            .find(|span| span.name.starts_with("invoke_agent"))
            .expect("root span");
        assert_eq!(root.parent_id, None, "root must not have a parent");
        let turn = spans
            .iter()
            .find(|span| span.name.starts_with("kiana.session.turn"))
            .expect("turn span");
        assert_eq!(
            turn.parent_id,
            Some(root.id),
            "turn span must be a child of the agent run"
        );
        let chat = spans
            .iter()
            .find(|span| span.name.starts_with("chat "))
            .expect("chat span");
        assert_eq!(
            chat.parent_id,
            Some(turn.id),
            "chat span must be a child of the turn"
        );
        let turns: Vec<_> = spans
            .iter()
            .filter(|span| span.name.starts_with("kiana.session.turn"))
            .collect();
        assert_eq!(turns.len(), 2);
        for turn in turns {
            let [
                Some(kiana_telemetry::AttributeValue::Number(ttft)),
                Some(kiana_telemetry::AttributeValue::Number(ttfm)),
            ] = [
                turn.attributes.get("kiana.turn.ttft_ms"),
                turn.attributes.get("kiana.turn.ttfm_ms"),
            ]
            else {
                panic!("missing stream timings in {:?}", turn.attributes);
            };
            assert!(*ttft >= 0.0 && ttft <= ttfm);
        }
        let metrics = memory.get_metrics();
        for name in [SESSION_TURNS, TURN_TTFT_MS, TURN_TTFM_MS] {
            assert_eq!(
                metrics.iter().filter(|metric| metric.name == name).count(),
                2,
                "{name}"
            );
        }
        let ttft_metrics: Vec<_> = metrics
            .iter()
            .filter(|metric| metric.name == GEN_AI_TIME_TO_FIRST_CHUNK)
            .collect();
        assert_eq!(
            ttft_metrics.len(),
            2,
            "each model call records a first-chunk histogram"
        );
        for metric in ttft_metrics {
            assert_eq!(metric.kind, MetricKind::Histogram);
            assert_eq!(metric.unit.as_deref(), Some("ms"));
            assert!(metric.value >= 0.0, "{}", metric.value);
        }
        let tool = spans
            .iter()
            .find(|span| span.name.starts_with("execute_tool"))
            .expect("tool span");
        assert_eq!(
            tool.parent_id,
            Some(turn.id),
            "tool span must be a child of the turn"
        );
        harness.cleanup();
    })
    .await;
}

/// `flush()` 必须把 traces / logs / metrics 三类数据都交给 OTLP exporter。
#[tokio::test]
async fn flush_exports_traces_logs_and_metrics() {
    run(async {
        let mut collector = spawn_collector().await;
        let mut config = OtlpConfig::default().with_protocol(OtlpProtocol::HttpJson);
        if let Some(collector) = &collector {
            config.endpoint.clone_from(&collector.endpoint);
        } else {
            config = config.with_header(INVALID_HEADER, "invalid");
        }
        let exporter = Arc::new(OtlpExporter::new(config).expect("exporter"));
        let telemetry = Arc::new(SessionTelemetry::new().with_exporter(Arc::clone(&exporter)));
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![bash_step("echo flushed"), faux_text_response("done")]);
        harness
            .session
            .prompt("run".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        assert!(
            !telemetry.recorded_logs().is_empty(),
            "API calls must buffer a structured log"
        );
        let outcome = telemetry.flush().await;
        assert_eq!(outcome.attempted_requests, 3);
        if let Some(collector) = &mut collector {
            assert!(outcome.is_success(), "{outcome:?}");
            assert!(outcome.exported_spans > 0);
            assert!(outcome.exported_logs > 0);
            assert!(outcome.exported_metrics > 0);
            let mut paths: Vec<_> = collector
                .take_requests()
                .into_iter()
                .map(|request| request.path)
                .collect();
            paths.sort();
            assert_eq!(paths, ["/v1/logs", "/v1/metrics", "/v1/traces"]);
        } else {
            assert_eq!(outcome.failures.len(), 3, "{outcome:?}");
            assert!(telemetry.recorded_logs().is_empty());
            let failed = |signal| exporter.dropped_count(signal, DropReason::ExportFailed);
            let counts = OtlpSignal::ALL.map(failed);
            assert!(counts.into_iter().all(|count| count > 0));
            let diagnostics = telemetry.flush().await;
            assert_eq!(diagnostics.attempted_requests, 1, "{diagnostics:?}");
            assert_eq!(diagnostics.failures.len(), 1, "{diagnostics:?}");
            assert!(
                diagnostics.failures[0].contains("metrics:"),
                "{diagnostics:?}"
            );
            assert_eq!(OtlpSignal::ALL.map(failed), counts);
        }
        harness.cleanup();
    })
    .await;
}

/// 会话的 bash 子进程能看到当前 run 的 W3C `TRACEPARENT`（未设置 TRACESTATE）。
#[tokio::test]
async fn bash_children_receive_the_session_traceparent() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            bash_step(r#"printf '%s|%s' "$TRACEPARENT" "${TRACESTATE-unset}""#),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("trace".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let result = get_tool_result(&harness, "bash");
        let text = strip_elapsed_note(&get_message_text(
            &kiana_agent_core::types::AgentMessage::Standard(kiana_ai::types::Message::ToolResult(
                result,
            )),
        ));
        let (traceparent, tracestate) = text.split_once('|').expect("both values present");
        let parts: Vec<&str> = traceparent.trim().split('-').collect();
        assert_eq!(parts.len(), 4, "not a W3C traceparent: {text}");
        assert_eq!(parts[0], "00");
        assert_eq!(parts[1].len(), 32, "{text}");
        assert_eq!(parts[2].len(), 16, "{text}");
        assert!(parts[1].chars().all(|ch| ch.is_ascii_hexdigit()));
        assert!(parts[2].chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(tracestate.trim(), "unset", "TRACESTATE must not leak in");
        harness.cleanup();
    })
    .await;
}

/// bash 子进程的 `TRACEPARENT` 必须指向本次 `execute_tool` span（不是根 span），
/// 且 `execute_tool` 的结束时间落在工具真实执行区间内。
#[tokio::test]
async fn bash_traceparent_uses_the_tool_span_id() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            bash_step(r#"printf '%s' "$TRACEPARENT""#),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("trace".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let result = get_tool_result(&harness, "bash");
        let text = get_message_text(&kiana_agent_core::types::AgentMessage::Standard(
            kiana_ai::types::Message::ToolResult(result),
        ));
        let traceparent = text.trim();
        let parts: Vec<&str> = traceparent.split('-').collect();
        assert_eq!(parts.len(), 4, "not a W3C traceparent: {text}");

        let stored = telemetry.recorded_spans().await;
        let tool = stored
            .iter()
            .find(|span| span.name.starts_with("execute_tool"))
            .expect("tool span");
        let root = stored
            .iter()
            .find(|span| span.name.starts_with("invoke_agent"))
            .expect("root span");
        assert_eq!(
            parts[1],
            kiana_telemetry::otel::derive_trace_id(&tool.trace_id)
        );
        assert_eq!(
            parts[2],
            kiana_telemetry::otel::derive_span_id(&tool.id),
            "TRACEPARENT span id must be the execute_tool span id"
        );
        assert_ne!(
            parts[2],
            kiana_telemetry::otel::derive_span_id(&root.id),
            "TRACEPARENT span id must not be the run root span id"
        );
        assert!(
            tool.ended_ms >= tool.started_ms,
            "tool span must be settled on normal completion"
        );
        harness.cleanup();
    })
    .await;
}

fn read_step(path: &str) -> FauxResponseStep {
    let call = faux_tool_call(
        "read",
        serde_json::from_value(json!({"path": path})).unwrap(),
    );
    common::faux_tool_response(call, StopReason::ToolUse)
}

fn attr_text<'a>(span: &'a kiana_telemetry::index::StoredSpan, key: &str) -> Option<&'a str> {
    match span.attributes.get(key) {
        Some(kiana_telemetry::AttributeValue::String(value)) => Some(value),
        _ => None,
    }
}

/// 打开内容捕获时，读文件再回答的整条链路要导出系统提示、用户消息、工具定义、
/// 工具参数、工具结果和最终回答。
#[tokio::test]
async fn content_capture_on_exports_prompt_messages_tool_and_answer() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new().with_capture(ContentCapture::enabled()));
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            output_language: Some("中文".into()),
            ..Default::default()
        })
        .await;
        std::fs::write(
            harness.temp_dir.path().join("parser.txt"),
            "parser file content 42\n",
        )
        .unwrap();
        harness.set_responses(vec![
            read_step("parser.txt"),
            faux_text_response("文件里写着 42"),
        ]);
        harness
            .session
            .prompt(
                "请读 parser.txt 再回答".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("prompt");

        let spans = telemetry.recorded_spans().await;
        let chats: Vec<_> = spans
            .iter()
            .filter(|span| span.name.starts_with("chat "))
            .collect();
        assert_eq!(chats.len(), 2, "one chat span per model call");
        assert!(
            chats.iter().any(|span| {
                attr_text(span, "gen_ai.system.instructions").is_some_and(|text| !text.is_empty())
            }),
            "system prompt must be exported"
        );
        assert!(
            chats.iter().any(|span| {
                attr_text(span, "gen_ai.tool.definitions")
                    .is_some_and(|text| text.contains("\"read\""))
            }),
            "tool definitions must be exported"
        );
        assert!(
            chats.iter().any(|span| {
                attr_text(span, "gen_ai.input.messages")
                    .is_some_and(|text| text.contains("请读 parser.txt 再回答"))
            }),
            "user message must be exported"
        );
        assert!(
            chats.iter().any(|span| {
                attr_text(span, "gen_ai.output.messages")
                    .is_some_and(|text| text.contains("文件里写着 42"))
            }),
            "assistant answer must be exported"
        );
        let tool = spans
            .iter()
            .find(|span| span.name == "execute_tool read")
            .expect("tool span");
        assert!(
            attr_text(tool, "gen_ai.tool.call.arguments")
                .is_some_and(|text| text.contains("parser.txt"))
        );
        assert!(
            attr_text(tool, "gen_ai.tool.call.result")
                .is_some_and(|text| text.contains("parser file content 42")),
            "tool result must be exported"
        );
        harness.cleanup();
    })
    .await;
}

/// 关闭内容捕获时，端到端导出的 span、日志和指标里搜不到用户消息和文件内容。
#[tokio::test]
async fn content_capture_off_hides_user_message_and_file_content() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new().with_capture(ContentCapture::disabled()));
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            output_language: Some("中文".into()),
            ..Default::default()
        })
        .await;
        std::fs::write(
            harness.temp_dir.path().join("parser.txt"),
            "TOP-SECRET-FILE-BODY\n",
        )
        .unwrap();
        harness.set_responses(vec![
            read_step("parser.txt"),
            faux_text_response("TOP-SECRET-ANSWER"),
        ]);
        harness
            .session
            .prompt(
                "TOP-SECRET-USER-PROMPT".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("prompt");

        let spans = telemetry.recorded_spans().await;
        assert!(spans.iter().any(|span| span.name == "execute_tool read"));
        assert!(spans.iter().any(|span| span.name.starts_with("chat ")));
        for span in &spans {
            for key in span.attributes.keys() {
                assert!(
                    !key.starts_with("gen_ai.input.messages")
                        && !key.starts_with("gen_ai.output.messages")
                        && !key.starts_with("gen_ai.system.instructions")
                        && !key.starts_with("gen_ai.tool.definitions")
                        && !key.starts_with("gen_ai.tool.call.arguments")
                        && !key.starts_with("gen_ai.tool.call.result"),
                    "unexpected content attribute {key} on {}",
                    span.name
                );
            }
        }
        let dump = format!(
            "{spans:?}{:?}{:?}",
            telemetry.recorded_logs(),
            telemetry.memory().map(|memory| memory.get_metrics())
        );
        for secret in [
            "TOP-SECRET-USER-PROMPT",
            "TOP-SECRET-FILE-BODY",
            "TOP-SECRET-ANSWER",
        ] {
            assert!(!dump.contains(secret), "telemetry leaked {secret}");
        }
        harness.cleanup();
    })
    .await;
}

/// 工具结果里的假密钥在工具 span 上必须被脱敏。
#[tokio::test]
async fn tool_result_fake_secret_is_redacted() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new().with_capture(ContentCapture::enabled()));
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        std::fs::write(
            harness.temp_dir.path().join("secret.txt"),
            "api key sk-testsecret1234567890abc end\n",
        )
        .unwrap();
        harness.set_responses(vec![read_step("secret.txt"), faux_text_response("done")]);
        harness
            .session
            .prompt("read secret".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let spans = telemetry.recorded_spans().await;
        let tool = spans
            .iter()
            .find(|span| span.name == "execute_tool read")
            .expect("tool span");
        let result = attr_text(tool, "gen_ai.tool.call.result").expect("tool result");
        assert!(result.contains("[REDACTED]"), "result: {result}");
        assert!(
            !result.contains("sk-testsecret1234567890abc"),
            "result: {result}"
        );
        let dump = format!("{spans:?}");
        assert!(!dump.contains("sk-testsecret1234567890abc"));
        harness.cleanup();
    })
    .await;
}

fn error_response(message: &str) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Error),
            error_message: Some(message.to_string()),
            ..Default::default()
        },
    ))
}

fn bash_timeout_step(command: &str, timeout_secs: f64) -> FauxResponseStep {
    let mut args = IndexMap::new();
    args.insert("command".to_string(), json!(command));
    args.insert("timeout".to_string(), json!(timeout_secs));
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call("bash", args),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn message_stream(text: &str) -> AssistantMessageEventStream {
    let message = faux_assistant_message(text, FauxAssistantMessageOptions::default());
    let stream = create_assistant_message_event_stream();
    let _ = stream.push(AssistantMessageEvent::Done {
        reason: DoneReason::Stop,
        message: Box::new(message.clone()),
    });
    stream.end(message);
    stream
}

/// 轮数预算用完的运行要标成失败，并写清停止原因是轮数上限；启动阶段也留下 span 和指标。
#[tokio::test]
async fn turn_limit_run_is_marked_failed_and_startup_phases_are_recorded() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        let budget = budget_handle(
            BudgetConfig::default().with_max_turns(1),
            &harness.agent.model(),
        );
        harness.agent.set_budget(Some(budget));
        harness.set_responses(vec![bash_step("echo turn one"), faux_text_response("done")]);
        harness
            .session
            .prompt("budget".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let spans = telemetry.recorded_spans().await;
        let root = spans
            .iter()
            .find(|span| span.name.starts_with("invoke_agent"))
            .expect("root span");
        assert_eq!(attr_text(root, "kiana.run.stop_reason"), Some("turn_limit"));
        assert!(
            matches!(
                &root.status,
                SpanStatus::Error { error: Some(error) }
                    if error.name == "turn_limit" && error.message == "turn budget exhausted"
            ),
            "{:?}",
            root.status
        );

        let startup_spans: Vec<_> = spans
            .iter()
            .filter(|span| span.name.starts_with("kiana.session.startup "))
            .collect();
        let mut phases: Vec<&str> = startup_spans
            .iter()
            .filter_map(|span| attr_text(span, "kiana.startup.phase"))
            .collect();
        phases.sort_unstable();
        assert_eq!(phases.as_slice(), ["config", "hooks", "session"]);
        for span in &startup_spans {
            assert!(
                matches!(
                    span.attributes.get("kiana.startup.duration_ms"),
                    Some(AttributeValue::Number(duration)) if *duration >= 0.0
                ),
                "{:?}",
                span.attributes
            );
        }
        let metrics = telemetry
            .memory()
            .expect("in-memory telemetry")
            .get_metrics();
        let mut metric_phases: Vec<&str> = metrics
            .iter()
            .filter(|metric| metric.name == STARTUP_PHASE_DURATION_MS)
            .filter_map(|metric| match metric.attributes.get("phase") {
                Some(AttributeValue::String(phase)) => Some(phase.as_str()),
                _ => None,
            })
            .collect();
        metric_phases.sort_unstable();
        assert_eq!(metric_phases.as_slice(), ["config", "hooks", "session"]);
        harness.cleanup();
    })
    .await;
}

/// 模拟服务回 400 且正文带假密钥：chat span 的 error.type 是固定的“请求无效”，
/// 内存记录和 OTLP 导出里都不能出现密钥。
#[tokio::test]
async fn invalid_request_error_type_is_fixed_and_export_scrubs_secret() {
    run(async {
        let secret = "sk-fake-secret-123456";
        let mut collector = spawn_collector().await;
        let mut config = OtlpConfig::default().with_protocol(OtlpProtocol::HttpJson);
        if let Some(collector) = &collector {
            config.endpoint.clone_from(&collector.endpoint);
        } else {
            config = config.with_header(INVALID_HEADER, "invalid");
        }
        let exporter = Arc::new(OtlpExporter::new(config).expect("exporter"));
        let telemetry = Arc::new(
            SessionTelemetry::new()
                .with_capture(ContentCapture::enabled())
                .with_exporter(Arc::clone(&exporter)),
        );
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![error_response(&format!(
            "400 bad request: invalid api key {secret}"
        ))]);
        harness
            .session
            .prompt("trigger".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let spans = telemetry.recorded_spans().await;
        let chat = spans
            .iter()
            .find(|span| span.name.starts_with("chat "))
            .expect("chat span");
        assert_eq!(attr_text(chat, "error.type"), Some("invalid_request"));
        assert!(
            matches!(
                &chat.status,
                SpanStatus::Error { error: Some(error) }
                    if error.name == "invalid_request"
                        && error.message.contains("[REDACTED]")
                        && !error.message.contains(secret)
            ),
            "{:?}",
            chat.status
        );
        let root = spans
            .iter()
            .find(|span| span.name.starts_with("invoke_agent"))
            .expect("root span");
        assert_eq!(attr_text(root, "kiana.run.stop_reason"), Some("error"));
        assert!(
            matches!(
                &root.status,
                SpanStatus::Error { error: Some(error) }
                    if error.name == "error"
                        && error.message.contains("[REDACTED]")
                        && !error.message.contains(secret)
            ),
            "{:?}",
            root.status
        );
        let dump = format!(
            "{spans:?}{:?}{:?}",
            telemetry.recorded_logs(),
            telemetry.memory().map(|memory| memory.get_metrics())
        );
        assert!(
            !dump.contains(secret),
            "in-memory telemetry leaked the secret"
        );
        assert!(dump.contains("[REDACTED]"), "expected redaction marker");

        let outcome = telemetry.flush().await;
        if let Some(collector) = &mut collector {
            assert!(outcome.is_success(), "{outcome:?}");
            let bodies: Vec<String> = collector
                .take_requests()
                .into_iter()
                .map(|request| String::from_utf8_lossy(&request.body).into_owned())
                .collect();
            assert_eq!(bodies.len(), 3, "traces/logs/metrics must all be exported");
            let exported = bodies.concat();
            assert!(
                !exported.contains(secret),
                "OTLP export leaked the secret: {exported}"
            );
            assert!(
                exported.contains("[REDACTED]"),
                "OTLP export missing redaction marker"
            );
        } else {
            assert_eq!(outcome.failures.len(), 3, "{outcome:?}");
        }
        harness.cleanup();
    })
    .await;
}

/// 工具超时要记成 tool_timeout；模型调用的 SSE 事件挂在 chat span 上并记指标。
#[tokio::test]
async fn tool_timeout_has_its_own_error_type_and_sse_events_attach_to_chat() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            bash_timeout_step("sleep 5", 0.1),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("timeout".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let spans = telemetry.recorded_spans().await;
        let tool = spans
            .iter()
            .find(|span| span.name == "execute_tool bash")
            .expect("tool span");
        assert_eq!(attr_text(tool, "kiana.tool.status"), Some("timeout"));
        assert_eq!(attr_text(tool, "error.type"), Some("tool_timeout"));
        assert!(
            matches!(
                &tool.status,
                SpanStatus::Error { error: Some(error) } if error.name == "tool_timeout"
            ),
            "{:?}",
            tool.status
        );
        let root = spans
            .iter()
            .find(|span| span.name.starts_with("invoke_agent"))
            .expect("root span");
        assert_eq!(attr_text(root, "kiana.run.stop_reason"), Some("normal"));
        assert_eq!(root.status, SpanStatus::Ok);

        let chats: Vec<_> = spans
            .iter()
            .filter(|span| span.name.starts_with("chat "))
            .collect();
        assert_eq!(chats.len(), 2);
        assert!(
            chats
                .iter()
                .flat_map(|span| span.events.iter())
                .any(|event| event.name.starts_with("sse.")),
            "expected SSE events on chat spans"
        );
        let sse_metrics: Vec<_> = telemetry
            .memory()
            .expect("in-memory telemetry")
            .get_metrics()
            .into_iter()
            .filter(|metric| metric.name == SSE_EVENTS)
            .collect();
        assert!(!sse_metrics.is_empty());
        assert!(sse_metrics.iter().all(|metric| metric.value == 1.0));
        assert!(sse_metrics.iter().all(|metric| {
            matches!(
                metric.attributes.get("event.type"),
                Some(AttributeValue::String(kind)) if !kind.is_empty()
            )
        }));
        harness.cleanup();
    })
    .await;
}

/// 权限规则拦下的工具调用要记成 tool_blocked，与超时和用户取消区分开。
#[tokio::test]
async fn permission_blocked_tool_has_its_own_error_type() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(json!({
                "permissions": {
                    "mode": "bypass",
                    "rules": [{"tool": "bash", "decision": "deny", "reason": "managed deny"}]
                }
            }))),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![bash_step("echo blocked"), faux_text_response("done")]);
        harness
            .session
            .prompt("blocked".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let spans = telemetry.recorded_spans().await;
        let tool = spans
            .iter()
            .find(|span| span.name == "execute_tool bash")
            .expect("tool span");
        assert_eq!(attr_text(tool, "kiana.tool.status"), Some("blocked"));
        assert_eq!(attr_text(tool, "error.type"), Some("tool_blocked"));
        assert!(
            matches!(
                &tool.status,
                SpanStatus::Error { error: Some(error) } if error.name == "tool_blocked"
            ),
            "{:?}",
            tool.status
        );
        harness.cleanup();
    })
    .await;
}

/// 用户取消正在执行的工具时，工具记成 tool_aborted，整次运行记成 cancelled。
#[cfg(unix)]
#[tokio::test]
async fn cancelled_tool_has_its_own_error_type_and_run_is_marked_cancelled() {
    use std::time::Duration;

    use kiana_policy::PermissionMode;

    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let ready = harness.temp_dir.path().join("bash-running");
        harness.set_responses(vec![faux_tool_response(
            faux_tool_call(
                "bash",
                [(
                    "command".into(),
                    json!(
                        "printf 'output before cancellation\\n'; touch bash-running; exec sleep 30"
                    ),
                )]
                .into(),
            ),
            StopReason::ToolUse,
        )]);
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                session.prompt(
                    "Run the cancellation fixture".into(),
                    PromptOptions::default()
                ),
                async {
                    while !ready.exists() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    session.abort().await;
                }
            )
        })
        .await
        .expect("Running bash tool did not settle after cancellation");
        result.expect("prompt");

        let spans = telemetry.recorded_spans().await;
        let tool = spans
            .iter()
            .find(|span| span.name == "execute_tool bash")
            .expect("tool span");
        assert_eq!(attr_text(tool, "kiana.tool.status"), Some("aborted"));
        assert_eq!(attr_text(tool, "error.type"), Some("tool_aborted"));
        assert!(
            matches!(
                &tool.status,
                SpanStatus::Error { error: Some(error) } if error.name == "tool_aborted"
            ),
            "{:?}",
            tool.status
        );
        let root = spans
            .iter()
            .find(|span| span.name.starts_with("invoke_agent"))
            .expect("root span");
        assert_eq!(attr_text(root, "kiana.run.stop_reason"), Some("cancelled"));
        assert!(
            matches!(
                &root.status,
                SpanStatus::Error { error: Some(error) }
                    if error.name == "cancelled" && error.message == "run cancelled"
            ),
            "{:?}",
            root.status
        );
        harness.cleanup();
    })
    .await;
}

/// 模拟服务先回两次 429 再成功：只有一个模型调用 span，下面挂两个重试事件，等待时长来自响应头。
#[tokio::test]
async fn retries_attach_to_the_single_chat_span_with_delay_from_headers() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_stream = Arc::clone(&calls);
        let custom_stream: StreamFn = Arc::new(move |_model, _context, options| {
            let on_retry = options.and_then(|options| options.base.on_retry);
            let calls = Arc::clone(&calls_for_stream);
            Box::pin(async move {
                retry_provider_request(
                    move || {
                        let calls = Arc::clone(&calls);
                        async move {
                            let index = calls.fetch_add(1, Ordering::SeqCst);
                            if index < 2 {
                                let delay: &'static str = if index == 0 { "10" } else { "20" };
                                let header: HeaderLookup = Some(Arc::new(move |name: &str| {
                                    name.eq_ignore_ascii_case("retry-after-ms")
                                        .then(|| delay.to_string())
                                }));
                                Err(ProviderError {
                                    message: format!("429 rate limited attempt {}", index + 1),
                                    status: Some(429),
                                    header,
                                })
                            } else {
                                Ok(())
                            }
                        }
                    },
                    ProviderRetryOptions {
                        max_retries: Some(2),
                        max_retry_delay_ms: Some(100),
                        on_retry,
                        ..Default::default()
                    },
                )
                .await?;
                Ok(message_stream("ok"))
            })
        });
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            stream_fn: Some(custom_stream),
            ..Default::default()
        })
        .await;
        harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        assert_eq!(calls.load(Ordering::SeqCst), 3, "two retries then success");
        let spans = telemetry.recorded_spans().await;
        let chats: Vec<_> = spans
            .iter()
            .filter(|span| span.name.starts_with("chat "))
            .collect();
        assert_eq!(
            chats.len(),
            1,
            "retries must stay under one model call span"
        );
        let chat = chats[0];
        assert_eq!(chat.status, SpanStatus::Ok);
        let retries: Vec<_> = chat
            .events
            .iter()
            .filter(|event| event.name == "kiana.api.retry")
            .collect();
        assert_eq!(retries.len(), 2, "{:?}", chat.events);
        for (event, (attempt, delay_ms)) in retries.iter().zip([(1.0, 10.0), (2.0, 20.0)]) {
            assert!(
                matches!(
                    event.attributes.get("kiana.retry.attempt"),
                    Some(AttributeValue::Number(value)) if *value == attempt
                ),
                "{:?}",
                event.attributes
            );
            assert!(
                matches!(
                    event.attributes.get("kiana.retry.reason"),
                    Some(AttributeValue::String(reason)) if reason.as_str() == "rate_limit"
                ),
                "{:?}",
                event.attributes
            );
            assert!(
                matches!(
                    event.attributes.get("kiana.retry.delay_ms"),
                    Some(AttributeValue::Number(value)) if *value == delay_ms
                ),
                "{:?}",
                event.attributes
            );
            assert!(
                matches!(
                    event.attributes.get("kiana.retry.model_switched"),
                    Some(AttributeValue::Boolean(false))
                ),
                "{:?}",
                event.attributes
            );
        }
        let retry_metrics: Vec<_> = telemetry
            .memory()
            .expect("in-memory telemetry")
            .get_metrics()
            .into_iter()
            .filter(|metric| metric.name == API_RETRIES)
            .collect();
        assert_eq!(retry_metrics.len(), 2);
        for metric in retry_metrics {
            assert_eq!(metric.value, 1.0);
            assert!(
                matches!(
                    metric.attributes.get("reason"),
                    Some(AttributeValue::String(reason)) if reason.as_str() == "rate_limit"
                ),
                "{:?}",
                metric.attributes
            );
            assert!(
                matches!(
                    metric.attributes.get("model_switched"),
                    Some(AttributeValue::String(switched)) if switched.as_str() == "false"
                ),
                "{:?}",
                metric.attributes
            );
        }
        harness.cleanup();
    })
    .await;
}

/// hook 执行要留下 `kiana.hook.run` span 和计数指标。
#[cfg(unix)]
#[tokio::test]
async fn hook_runs_are_recorded_as_spans_and_metrics() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "bypass"},
                "hooks": {
                    "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "exit 0"}]}]
                }
            }))),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![faux_text_response("done")]);
        harness
            .session
            .prompt("hook".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let spans = telemetry.recorded_spans().await;
        let hook = spans
            .iter()
            .find(|span| span.name == "kiana.hook.run")
            .expect("hook span");
        assert_eq!(
            attr_text(hook, "kiana.hook.event"),
            Some("UserPromptSubmit")
        );
        assert_eq!(attr_text(hook, "kiana.hook.outcome"), Some("success"));
        assert_eq!(attr_text(hook, "kiana.hook.name"), Some("command"));
        let hook_metrics: Vec<_> = telemetry
            .memory()
            .expect("in-memory telemetry")
            .get_metrics()
            .into_iter()
            .filter(|metric| metric.name == HOOK_RUNS)
            .collect();
        assert_eq!(hook_metrics.len(), 1, "{hook_metrics:?}");
        assert_eq!(hook_metrics[0].value, 1.0);
        assert!(
            matches!(
                hook_metrics[0].attributes.get("hook.event"),
                Some(AttributeValue::String(event)) if event.as_str() == "UserPromptSubmit"
            ),
            "{:?}",
            hook_metrics[0].attributes
        );
        assert!(
            matches!(
                hook_metrics[0].attributes.get("outcome"),
                Some(AttributeValue::String(outcome)) if outcome.as_str() == "success"
            ),
            "{:?}",
            hook_metrics[0].attributes
        );
        harness.cleanup();
    })
    .await;
}

fn general_purpose() -> kiana_session::agent_definition::AgentDefinition {
    builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .expect("builtin general-purpose")
}

/// 子代理的 span 写自己的会话编号和父会话编号，根 span 挂在父会话当前 turn 下，
/// 因此和父任务在同一个 trace 里；普通子代理不带工单属性。
#[tokio::test]
async fn subagent_spans_carry_own_conversation_id_and_join_parent_trace() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        let parent_session_id = harness.session.session_id();
        let root = telemetry
            .begin_agent_run("kiana")
            .await
            .expect("parent root span");
        let turn = telemetry
            .begin_turn(0, "parent-model")
            .await
            .expect("parent turn span");
        harness.set_responses(vec![faux_text_response("child done")]);
        let outcome = harness
            .session
            .spawn_subagent(
                general_purpose(),
                SubagentRuntimeOptions::default(),
                "finish the delegated task",
                None,
            )
            .await
            .expect("subagent");
        assert_eq!(outcome.terminal.terminal, SubagentTerminal::Completed);
        let child_session_id = outcome.link.child_session_id.clone();
        assert_ne!(child_session_id, parent_session_id);
        turn.finish().await;
        root.finish().await;
        telemetry.end_agent_run();

        let spans = telemetry.recorded_spans().await;
        let parent_turn = spans
            .iter()
            .find(|span| {
                span.name.starts_with("kiana.session.turn")
                    && attr_text(span, "gen_ai.conversation.id") == Some(parent_session_id.as_str())
            })
            .expect("parent turn span");
        let child_root = spans
            .iter()
            .find(|span| {
                span.name.starts_with("invoke_agent")
                    && attr_text(span, "gen_ai.conversation.id") == Some(child_session_id.as_str())
            })
            .expect("child root span");
        assert_eq!(
            child_root.parent_id.as_deref(),
            Some(parent_turn.id.as_str()),
            "child root must hang under the parent's active turn"
        );
        assert_eq!(
            child_root.trace_id, parent_turn.trace_id,
            "child trace must join the parent task trace"
        );
        assert_eq!(
            attr_text(child_root, "kiana.conversation.parent_id"),
            Some(parent_session_id.as_str())
        );
        assert_eq!(attr_text(child_root, "kiana.work.id"), None);
        assert_eq!(attr_text(child_root, "kiana.work.run_id"), None);
        assert_eq!(attr_text(parent_turn, "kiana.conversation.parent_id"), None);
        assert_eq!(attr_text(parent_turn, "kiana.work.id"), None);

        let child_turn = spans
            .iter()
            .find(|span| {
                span.name.starts_with("kiana.session.turn")
                    && attr_text(span, "gen_ai.conversation.id") == Some(child_session_id.as_str())
            })
            .expect("child turn span");
        assert_eq!(
            child_turn.parent_id.as_deref(),
            Some(child_root.id.as_str())
        );
        assert_eq!(child_turn.trace_id, parent_turn.trace_id);
        let child_chat = spans
            .iter()
            .find(|span| {
                span.name.starts_with("chat ")
                    && attr_text(span, "gen_ai.conversation.id") == Some(child_session_id.as_str())
            })
            .expect("child chat span");
        assert_eq!(
            child_chat.parent_id.as_deref(),
            Some(child_turn.id.as_str())
        );
        assert_eq!(child_chat.trace_id, parent_turn.trace_id);
        assert_eq!(
            attr_text(child_chat, "kiana.conversation.parent_id"),
            Some(parent_session_id.as_str())
        );
        // 父会话自己的 span 不写父会话编号，也不写工单属性。
        for span in spans.iter().filter(|span| {
            attr_text(span, "gen_ai.conversation.id") == Some(parent_session_id.as_str())
        }) {
            assert_eq!(
                attr_text(span, "kiana.conversation.parent_id"),
                None,
                "parent span {} must not claim a parent conversation",
                span.name
            );
            assert_eq!(attr_text(span, "kiana.work.id"), None);
            assert_eq!(attr_text(span, "kiana.work.run_id"), None);
        }
        harness.cleanup();
    })
    .await;
}

/// Work 请求的子代理 span 带工单编号与运行编号，方便按工单归集花费；父会话的 span 不带。
#[tokio::test]
async fn work_subagent_spans_carry_work_id_and_run_id() {
    run(async {
        let telemetry = Arc::new(SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "bypass"}}),
            )),
            ..Default::default()
        })
        .await;
        let parent_session_id = harness.session.session_id();
        let root = telemetry
            .begin_agent_run("kiana")
            .await
            .expect("parent root span");
        let turn = telemetry
            .begin_turn(0, "parent-model")
            .await
            .expect("parent turn span");
        harness.set_responses(vec![faux_text_response("work done")]);
        let outcome = harness
            .session
            .spawn_subagent_with_work(
                general_purpose(),
                SubagentRuntimeOptions::default(),
                "finish the work item",
                None,
                WorkOptions {
                    work_id: Some(WorkId(7)),
                    run_id: Some(RunId::new("run-7")),
                    ..Default::default()
                },
            )
            .await
            .expect("work run");
        assert_eq!(outcome.result.work_id, WorkId(7));
        assert_eq!(
            outcome.outcome.terminal.terminal,
            SubagentTerminal::Completed
        );
        let child_session_id = outcome.outcome.link.child_session_id.clone();
        turn.finish().await;
        root.finish().await;
        telemetry.end_agent_run();

        let spans = telemetry.recorded_spans().await;
        let child_root = spans
            .iter()
            .find(|span| {
                span.name.starts_with("invoke_agent")
                    && attr_text(span, "gen_ai.conversation.id") == Some(child_session_id.as_str())
            })
            .expect("child root span");
        assert_eq!(attr_text(child_root, "kiana.work.id"), Some("7"));
        assert_eq!(attr_text(child_root, "kiana.work.run_id"), Some("run-7"));
        let child_chat = spans
            .iter()
            .find(|span| {
                span.name.starts_with("chat ")
                    && attr_text(span, "gen_ai.conversation.id") == Some(child_session_id.as_str())
            })
            .expect("child chat span");
        assert_eq!(attr_text(child_chat, "kiana.work.id"), Some("7"));
        assert_eq!(attr_text(child_chat, "kiana.work.run_id"), Some("run-7"));
        for span in spans.iter().filter(|span| {
            attr_text(span, "gen_ai.conversation.id") == Some(parent_session_id.as_str())
        }) {
            assert_eq!(
                attr_text(span, "kiana.work.id"),
                None,
                "parent span {} must not carry the work id",
                span.name
            );
            assert_eq!(attr_text(span, "kiana.work.run_id"), None);
        }
        harness.cleanup();
    })
    .await;
}
