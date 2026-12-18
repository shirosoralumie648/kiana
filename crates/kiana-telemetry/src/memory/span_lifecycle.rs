//! 管理内存追踪中待结束的 span，在正常结算或守卫被释放时清理未完成状态。

use std::sync::Arc;

use super::{
    InMemoryParent, InMemorySpan, Inner, MemState, MutableRecordedSpan, carrier_id, carrier_trace,
    copy_attributes, copy_link, new_carrier, register_context, start_inert_span,
};
use crate::index::{
    BoxFuture, ErasedValue, SpanCallback, SpanOptions, SpanStatus, StatusError, TelemetryCarrier,
    TelemetryError, TelemetrySpan,
};
use crate::jsval;
use crate::metrics::DropReason;
use crate::otel::OtlpSignal;

/// Only the callback future can settle a span. Dropping it releases the active slot.
struct PendingSpan<'a> {
    inner: &'a Inner,
    index: usize,
    finished: bool,
}

impl Drop for PendingSpan<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let mut state = self.inner.state();
        if let Some(exporter) = &state.exporter {
            if exporter.signal_config(OtlpSignal::Traces).enabled {
                exporter.note_dropped(OtlpSignal::Traces, DropReason::Cancelled, 1);
            }
            state.spans.remove(&self.index);
        } else {
            // Keep the snapshot visible until capacity pressure, without treating it as settled.
            state.inactive_spans.insert(self.index);
        }
    }
}

/// Allocate a stable span key and register its carrier after releasing the state lock.
fn create_span(
    inner: &Inner,
    parent: Option<&InMemoryParent>,
    options: SpanOptions,
) -> Option<(usize, TelemetryCarrier)> {
    let started_ms = inner.clock.now_ms();
    let clock = inner.clock.now_monotonic_ms();
    let links = options
        .links
        .iter()
        .flatten()
        .filter_map(copy_link)
        .collect();
    let mut state = inner.state();
    if parent
        .and_then(|parent| parent.span_index)
        .is_some_and(|index| !state.has_open_span(index))
        || !state.make_room_for_span()
    {
        return None;
    }
    let index = state.next_span_id;
    state.next_span_id += 1;
    let id = index as f64;
    let trace = parent
        .and_then(|parent| carrier_trace(&parent.context))
        .map_or_else(
            || format!("{}:{}", inner.scope, jsval::js_number_text(id)),
            str::to_owned,
        );
    let context = new_carrier(&inner.scope, id, trace);
    state.spans.insert(
        index,
        MutableRecordedSpan {
            started_ms,
            clock,
            ended_ms: None,
            id,
            parent_id: parent.and_then(|parent| parent.local_id),
            context: context.clone(),
            parent_context: parent.map(|parent| parent.context.clone()),
            links,
            name: options.name,
            attributes: copy_attributes(options.attributes.as_ref()),
            events: Vec::new(),
            status: SpanStatus::Ok,
            explicit_status: false,
            settled: false,
            end_sequence: None,
        },
    );
    drop(state);
    register_context(&context);
    Some((index, context))
}

/// Assign the closing time using the monotonic duration. Explicit status takes precedence.
fn settle_span(inner: &Inner, index: usize, error: Option<&TelemetryError>) {
    let monotonic_now = inner.clock.now_monotonic_ms();
    let mut state = inner.state();
    let sequence = state.next_end_sequence;
    state.next_end_sequence += 1.0;
    if !MemState::admit(
        state.exporter.as_deref(),
        OtlpSignal::Traces,
        state.settled_spans,
    ) {
        state.spans.remove(&index);
        return;
    }

    let span = state.spans.get_mut(&index).expect("open span");
    if let Some(error) = error
        && !span.explicit_status
    {
        span.status = SpanStatus::Error {
            error: error.name().map(|name| StatusError {
                name: name.to_owned(),
                message: error.message.clone(),
            }),
        };
    }
    span.settled = true;
    span.ended_ms = Some(span.started_ms + monotonic_now - span.clock);
    span.end_sequence = Some(sequence);
    state.settled_spans += 1;
    state.inactive_spans.insert(index);
}

pub(super) fn start_in_memory_span<'a>(
    inner: Arc<Inner>,
    parent: Option<InMemoryParent>,
    options: SpanOptions,
    callback: SpanCallback<'a>,
) -> BoxFuture<'a, Result<ErasedValue, TelemetryError>> {
    Box::pin(async move {
        let Some((index, carrier)) = create_span(&inner, parent.as_ref(), options) else {
            return start_inert_span(Some(inner), callback).await;
        };
        let mut pending = PendingSpan {
            inner: &inner,
            index,
            finished: false,
        };
        let span: Arc<dyn TelemetrySpan> = Arc::new(InMemorySpan {
            inner: Arc::clone(&inner),
            index,
            carrier,
            parent_id: parent.as_ref().map(|parent| carrier_id(&parent.context)),
        });
        let result = callback(span).await;
        settle_span(&inner, index, result.as_ref().err());
        pending.finished = true;
        result
    })
}
