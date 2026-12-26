//! 各类 `record_*` 记录的属性构造与指标上报辅助。

use kiana_telemetry::{AttributeValue, SpanAttributes, names};

use super::{ApiCallRecord, CompactionRecord, HookRunRecord, SessionTelemetry, ToolCallRecord};

pub(crate) fn api_call_attributes(record: &ApiCallRecord) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    attributes.insert(
        "gen_ai.operation.name".into(),
        AttributeValue::String("chat".into()),
    );
    attributes.insert(
        "gen_ai.provider.name".into(),
        AttributeValue::String(record.provider.clone()),
    );
    attributes.insert(
        "gen_ai.request.model".into(),
        AttributeValue::String(record.model.clone()),
    );
    if let Some(response_model) = &record.response_model {
        attributes.insert(
            "gen_ai.response.model".into(),
            AttributeValue::String(response_model.clone()),
        );
    }
    if let Some(stop_reason) = &record.stop_reason {
        attributes.insert(
            "gen_ai.response.finish_reasons".into(),
            AttributeValue::String(stop_reason.clone()),
        );
    }
    attributes.insert(
        "gen_ai.usage.input_tokens".into(),
        AttributeValue::Number(record.usage.input as f64),
    );
    attributes.insert(
        "gen_ai.usage.output_tokens".into(),
        AttributeValue::Number(record.usage.output as f64),
    );
    attributes.insert(
        "gen_ai.usage.cache_read.input_tokens".into(),
        AttributeValue::Number(record.usage.cache_read as f64),
    );
    attributes.insert(
        "gen_ai.usage.cache_creation.input_tokens".into(),
        AttributeValue::Number(record.usage.cache_write as f64),
    );
    attributes.insert(
        "kiana.api.duration_ms".into(),
        AttributeValue::Number(record.duration_ms),
    );
    if let Some(cost_source) = &record.cost_source {
        attributes.insert(
            "kiana.cost.source".into(),
            AttributeValue::String(cost_source.clone()),
        );
    }
    if let Some(ttft) = record.ttft_ms {
        attributes.insert("kiana.api.ttft_ms".into(), AttributeValue::Number(ttft));
    }
    if let Some(ttfm) = record.ttfm_ms {
        attributes.insert("kiana.api.ttfm_ms".into(), AttributeValue::Number(ttfm));
    }
    if let Some(error_type) = &record.error_type {
        attributes.insert(
            "error.type".into(),
            AttributeValue::String(error_type.clone()),
        );
    }
    attributes
}

impl SessionTelemetry {
    pub(crate) fn record_api_log(&self, record: &ApiCallRecord) {
        let mut attributes = SpanAttributes::new();
        attributes.insert(
            "gen_ai.provider.name".into(),
            AttributeValue::String(record.provider.clone()),
        );
        attributes.insert(
            "gen_ai.request.model".into(),
            AttributeValue::String(record.model.clone()),
        );
        attributes.insert(
            "kiana.api.duration_ms".into(),
            AttributeValue::Number(record.duration_ms),
        );
        self.record_log(
            kiana_telemetry::otel::SeverityNumber::Info,
            "INFO",
            format!("chat {}", record.model),
            attributes,
        );
    }

    pub(crate) fn record_api_metrics(&self, record: &ApiCallRecord) {
        self.record_histogram(
            names::API_CALL_DURATION_MS,
            "ms",
            record.duration_ms,
            SpanAttributes::new(),
        );
        for (token_type, value) in [
            ("input", record.usage.input),
            ("output", record.usage.output),
            ("cache_read", record.usage.cache_read),
            ("cache_write", record.usage.cache_write),
        ] {
            let mut attributes = SpanAttributes::new();
            attributes.insert(
                "type".into(),
                AttributeValue::String(token_type.to_string()),
            );
            self.record_counter(names::API_CALL_TOKENS, value as f64, attributes);
        }
        if record.usage.cost.total != 0.0 || record.cost_source.is_some() {
            let mut attributes = SpanAttributes::new();
            attributes.insert(
                "cost_source".into(),
                AttributeValue::String(
                    record
                        .cost_source
                        .clone()
                        .unwrap_or_else(|| "unknown".into()),
                ),
            );
            self.record_counter(
                names::API_CALL_COST_USD,
                record.usage.cost.total,
                attributes,
            );
        }
    }

    pub(crate) fn record_tool_metrics(&self, record: &ToolCallRecord, kind: &str) {
        let mut metric_attributes = SpanAttributes::new();
        metric_attributes.insert(
            "status".into(),
            AttributeValue::String(record.status.as_str().to_string()),
        );
        metric_attributes.insert("tool.kind".into(), AttributeValue::String(kind.to_string()));
        self.record_counter(names::TOOL_CALLS, 1.0, metric_attributes.clone());
        self.record_histogram(
            names::TOOL_CALL_DURATION_MS,
            "ms",
            record.duration_ms,
            metric_attributes,
        );
    }

    pub(crate) fn compaction_attributes(&self, record: &CompactionRecord) -> SpanAttributes {
        let mut attributes = SpanAttributes::new();
        for (key, value) in [
            ("kiana.compaction.trigger", record.trigger.as_str()),
            ("kiana.compaction.outcome", record.outcome.as_str()),
        ] {
            attributes.insert(key.into(), AttributeValue::String(value.to_string()));
        }
        attributes.insert(
            "kiana.compaction.input_tokens".into(),
            AttributeValue::Number(record.input_tokens as f64),
        );
        attributes.insert(
            "kiana.compaction.output_tokens".into(),
            AttributeValue::Number(record.output_tokens as f64),
        );
        let mut metric_attributes = SpanAttributes::new();
        metric_attributes.insert(
            "trigger".into(),
            AttributeValue::String(record.trigger.clone()),
        );
        metric_attributes.insert(
            "outcome".into(),
            AttributeValue::String(record.outcome.clone()),
        );
        self.record_counter(names::COMPACTIONS, 1.0, metric_attributes);
        self.record_histogram(
            names::COMPACTION_DURATION_MS,
            "ms",
            record.duration_ms,
            SpanAttributes::new(),
        );
        attributes
    }

    pub(crate) fn hook_attributes(&self, record: &HookRunRecord) -> SpanAttributes {
        let mut attributes = SpanAttributes::new();
        attributes.insert(
            "kiana.hook.event".into(),
            AttributeValue::String(record.hook_event.clone()),
        );
        attributes.insert(
            "kiana.hook.outcome".into(),
            AttributeValue::String(record.outcome.clone()),
        );
        if let Some(name) = &record.hook_name {
            attributes.insert(
                "kiana.hook.name".into(),
                AttributeValue::String(name.clone()),
            );
        }
        let mut metric_attributes = SpanAttributes::new();
        metric_attributes.insert(
            "hook.event".into(),
            AttributeValue::String(record.hook_event.clone()),
        );
        metric_attributes.insert(
            "outcome".into(),
            AttributeValue::String(record.outcome.clone()),
        );
        self.record_counter(names::HOOK_RUNS, 1.0, metric_attributes);
        self.record_histogram(
            names::HOOK_RUN_DURATION_MS,
            "ms",
            record.duration_ms,
            SpanAttributes::new(),
        );
        attributes
    }

    pub(crate) fn startup_attributes(&self, phase: &str, duration_ms: f64) -> SpanAttributes {
        let mut attributes = SpanAttributes::new();
        attributes.insert(
            "kiana.startup.phase".into(),
            AttributeValue::String(phase.to_string()),
        );
        attributes.insert(
            "kiana.startup.duration_ms".into(),
            AttributeValue::Number(duration_ms),
        );
        let mut metric_attributes = SpanAttributes::new();
        metric_attributes.insert("phase".into(), AttributeValue::String(phase.to_string()));
        self.record_histogram(
            names::STARTUP_PHASE_DURATION_MS,
            "ms",
            duration_ms,
            metric_attributes,
        );
        attributes
    }
}

pub(crate) fn tool_call_attributes(record: &ToolCallRecord, kind: &str) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    attributes.insert(
        "gen_ai.operation.name".into(),
        AttributeValue::String("execute_tool".into()),
    );
    attributes.insert(
        "gen_ai.tool.name".into(),
        AttributeValue::String(record.tool_name.clone()),
    );
    attributes.insert(
        "gen_ai.tool.call.id".into(),
        AttributeValue::String(record.tool_call_id.clone()),
    );
    attributes.insert(
        "kiana.tool.kind".into(),
        AttributeValue::String(kind.to_string()),
    );
    attributes.insert(
        "kiana.tool.status".into(),
        AttributeValue::String(record.status.as_str().to_string()),
    );
    attributes.insert(
        "kiana.tool.duration_ms".into(),
        AttributeValue::Number(record.duration_ms),
    );
    if let Some(error_type) = &record.error_type {
        attributes.insert(
            "kiana.tool.error_type".into(),
            AttributeValue::String(error_type.clone()),
        );
        attributes.insert(
            "error.type".into(),
            AttributeValue::String(error_type.clone()),
        );
    }
    attributes
}
