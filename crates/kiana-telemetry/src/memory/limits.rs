//! Admission limits for the in-memory telemetry queues.
use crate::metrics::DropReason;
#[cfg(not(target_arch = "wasm32"))]
use crate::otel::OtlpExporter;
use crate::otel::{OtlpSignal, ResolvedSignalConfig};

/// Buffers only need admission limits. A wasm host can use bounded in-memory
/// telemetry without linking the native network exporter or a runtime thread.
pub(super) trait ExportLimits: Send + Sync {
    fn signal_config(&self, signal: OtlpSignal) -> &ResolvedSignalConfig;
    fn note_dropped(&self, signal: OtlpSignal, reason: DropReason, count: usize);
}

#[cfg(not(target_arch = "wasm32"))]
impl ExportLimits for OtlpExporter {
    fn signal_config(&self, signal: OtlpSignal) -> &ResolvedSignalConfig {
        self.signal_config(signal)
    }
    fn note_dropped(&self, signal: OtlpSignal, reason: DropReason, count: usize) {
        self.note_dropped(signal, reason, count)
    }
}
