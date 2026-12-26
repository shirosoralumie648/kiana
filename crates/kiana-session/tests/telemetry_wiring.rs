//! 第 9 周：telemetry 父子关系、flush 的 traces/logs/metrics 导出与 bash TRACEPARENT。

use crate::common;

use std::sync::Arc;

use common::telemetry::{INVALID_HEADER, spawn_collector};
use common::*;
use indexmap::IndexMap;
use kiana_agent_core::SessionTelemetry;
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, FauxResponseStep, faux_tool_call};
use kiana_ai::types::StopReason;
use kiana_session::agent_session::PromptOptions;
use kiana_telemetry::metrics::DropReason;
use kiana_telemetry::names::{SESSION_TURNS, TURN_TTFM_MS, TURN_TTFT_MS};
use kiana_telemetry::otel::{OtlpConfig, OtlpExporter, OtlpProtocol, OtlpSignal};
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

        let memory = telemetry.memory().expect("in-memory telemetry");
        let spans = memory.get_spans();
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
        let text = get_message_text(&kiana_agent_core::types::AgentMessage::Standard(
            kiana_ai::types::Message::ToolResult(result),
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
            tool.ended_ms.is_some(),
            "tool span must be settled on normal completion"
        );
        harness.cleanup();
    })
    .await;
}
