use std::future::pending;
use std::sync::Arc;

use kiana_telemetry::metrics::DropReason;
use kiana_telemetry::otel::settings::DEFAULT_MAX_QUEUED_PER_SIGNAL;
use kiana_telemetry::otel::{AnyValue, OtlpExporter, OtlpSignal, TelemetrySettings, log_record};
use kiana_telemetry::testing::poll_once;
use kiana_telemetry::{InMemoryTelemetryContext, SpanOptions, TelemetryContextExt};

const LIMIT: usize = DEFAULT_MAX_QUEUED_PER_SIGNAL;

fn span_options(name: impl Into<String>) -> SpanOptions {
    SpanOptions {
        name: name.into(),
        ..SpanOptions::default()
    }
}

#[tokio::test]
async fn no_exporter_evicts_the_oldest_records_in_each_signal() {
    let memory = InMemoryTelemetryContext::new();
    let counter = memory.counter("test.counter", None);
    let overflow = 7;

    for index in 0..LIMIT + overflow {
        memory
            .start_span_typed(span_options(index.to_string()), |_| Box::pin(async {}))
            .await
            .unwrap();
        counter.add(index as f64, None);
        memory.record_log(log_record(index.to_string(), Vec::new(), None, None));
    }

    let spans = memory.drain_spans();
    let metrics = memory.drain_metrics();
    let logs = memory.drain_logs();
    assert_eq!(
        (spans.len(), metrics.len(), logs.len()),
        (LIMIT, LIMIT, LIMIT)
    );
    for (position, index) in (overflow..LIMIT + overflow).enumerate() {
        assert_eq!(spans[position].name, index.to_string());
        assert_eq!(metrics[position].value, index as f64);
        assert_eq!(
            logs[position].body,
            Some(AnyValue::StringValue(index.to_string()))
        );
    }
    assert!(memory.get_spans().is_empty());
    assert!(memory.get_metrics().is_empty());
    assert!(memory.get_logs().is_empty());
}

#[tokio::test]
async fn canceled_spans_are_evicted_while_their_active_parent_is_kept() {
    let memory = InMemoryTelemetryContext::new();
    memory
        .start_span_typed(span_options("parent"), |parent| {
            Box::pin(async move {
                for index in 0..LIMIT + 2 {
                    let mut child = parent
                        .start_span_typed(span_options(format!("canceled-{index}")), |_| {
                            Box::pin(pending::<()>())
                        });
                    assert!(poll_once(&mut child).is_pending());
                }
                parent.add_event("still active", None);
            })
        })
        .await
        .unwrap();

    let spans = memory.get_spans();
    assert_eq!(spans.len(), LIMIT);
    assert_eq!(spans[0].name, "parent");
    assert!(spans[0].settled);
    assert_eq!(spans[0].events[0].name, "still active");
    assert_eq!(spans[1].name, "canceled-3");
    assert_eq!(spans[LIMIT - 1].name, format!("canceled-{}", LIMIT + 1));
    assert!(
        spans[1..]
            .iter()
            .all(|span| !span.settled && span.parent_id == Some(1.0))
    );
    let drained = memory.drain_spans();
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].name, "parent");
}

#[tokio::test]
async fn full_active_capacity_executes_the_callback_and_recovers_on_cancellation() {
    let memory = InMemoryTelemetryContext::new();
    let mut active = Vec::with_capacity(LIMIT);
    for _ in 0..LIMIT {
        let mut future =
            memory.start_span_typed(span_options("active"), |_| Box::pin(pending::<()>()));
        assert!(poll_once(&mut future).is_pending());
        active.push(future);
    }

    let inert = memory
        .start_span_typed(span_options("overflow"), |span| {
            Box::pin(async move { span.span_context_id().span_id.is_empty() })
        })
        .await
        .unwrap();
    assert!(inert);
    assert_eq!(memory.get_spans().len(), LIMIT);

    drop(active.remove(0));
    memory
        .start_span_typed(span_options("replacement"), |_| Box::pin(async {}))
        .await
        .unwrap();
    let spans = memory.get_spans();
    assert_eq!(spans.len(), LIMIT);
    assert_eq!(spans[0].id, 2.0);
    assert_eq!(spans[LIMIT - 1].name, "replacement");
    assert!(spans[LIMIT - 1].settled);
}

#[test]
fn canceled_span_is_removed_when_an_exporter_is_bound() {
    let memory = InMemoryTelemetryContext::new();
    let exporter = Arc::new(
        OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |_| None).unwrap(),
    );
    memory.bind_exporter(exporter.clone());

    let mut future =
        memory.start_span_typed(span_options("canceled"), |_| Box::pin(pending::<()>()));
    assert!(poll_once(&mut future).is_pending());
    assert_eq!(memory.get_spans().len(), 1);
    drop(future);

    assert!(memory.get_spans().is_empty());
    assert!(memory.drain_spans().is_empty());
    assert_eq!(
        exporter.dropped_count(OtlpSignal::Traces, DropReason::Cancelled),
        1
    );
}
