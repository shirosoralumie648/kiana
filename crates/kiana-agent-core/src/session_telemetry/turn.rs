//! 回合结束时汇总耗时与停止原因。首个 token 和首条消息的时间分别按实际观测记录。

use kiana_telemetry::{AttributeValue, SpanAttributes, names};

use super::{SessionSpan, SessionTelemetry, TurnTracker};

impl SessionTelemetry {
    /// Records turn timings and closes the span opened at the beginning of the turn.
    pub async fn finish_turn(
        &self,
        turn: Option<SessionSpan>,
        tracker: &TurnTracker,
        stop_reason: Option<&str>,
    ) {
        let mut attributes = SpanAttributes::new();
        if let Some(reason) = stop_reason {
            attributes.insert(
                "kiana.turn.stop_reason".into(),
                AttributeValue::String(reason.to_owned()),
            );
        }
        attributes.insert(
            "kiana.turn.duration_ms".into(),
            AttributeValue::Number(tracker.elapsed_ms()),
        );
        if let Some(ttft) = tracker.ttft_ms() {
            attributes.insert("kiana.turn.ttft_ms".into(), AttributeValue::Number(ttft));
            self.record_histogram(names::TURN_TTFT_MS, "ms", ttft, SpanAttributes::new());
        }
        if let Some(ttfm) = tracker.ttfm_ms() {
            attributes.insert("kiana.turn.ttfm_ms".into(), AttributeValue::Number(ttfm));
            self.record_histogram(names::TURN_TTFM_MS, "ms", ttfm, SpanAttributes::new());
        }
        self.record_counter(names::SESSION_TURNS, 1.0, SpanAttributes::new());
        if let Some(turn) = turn {
            turn.span().set_attributes(attributes);
            turn.finish().await;
        }
        self.end_turn();
    }
}
