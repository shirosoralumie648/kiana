//! Input-order export of batch results and source evidence.

use super::BatchError;
use super::store::BatchStore;
use serde_json::Value;

impl BatchStore {
    /// Exports all rows in input order, never in completion order.
    pub fn export_csv(&self, batch_id: &str) -> Result<String, BatchError> {
        let spec = self.load_spec(batch_id)?;
        let records = self.load_items(&spec)?;
        let header = [
            "index",
            "id",
            "source",
            "input_version",
            "source_version",
            "task_version",
            "task",
            "status",
            "attempts",
            "needs_review",
            "result_input_version",
            "result",
            "citations",
            "receipt_id",
            "cost_usd",
            "tokens",
            "error",
            "review_reason",
            "removed",
            "prior_attempts",
            "result_source_path",
            "result_source_version",
            "claimed_result_input_version",
            "result_evidence",
            "other_review_reason",
        ];
        let mut lines = vec![header.join(",")];
        for (row, record) in spec.rows.iter().zip(records.iter()) {
            if record.id != row.id || record.index != row.index {
                return Err(BatchError::State(format!(
                    "record {} does not match manifest row {}",
                    record.id, row.id
                )));
            }
            let result_text = match &record.result {
                None => String::new(),
                Some(Value::String(text)) => text.clone(),
                Some(value) => kiana_json::stringify_native(value),
            };
            let citations = record
                .citations
                .iter()
                .map(|citation| format!("{}:{}", citation.source, citation.location))
                .collect::<Vec<_>>()
                .join("; ");
            let fields = [
                row.index.to_string(),
                row.id.clone(),
                row.source.clone(),
                row.input_version.clone(),
                row.source_version.clone(),
                row.task_version.clone(),
                row.task.clone(),
                record.status.as_str().to_string(),
                record.attempts.to_string(),
                record.needs_review.to_string(),
                record.result_input_version.clone().unwrap_or_default(),
                result_text,
                citations,
                record
                    .receipt
                    .as_ref()
                    .map_or_else(String::new, |receipt| receipt.id.clone()),
                format!("{:.6}", record.cost_usd),
                record.tokens.to_string(),
                record.error.clone().unwrap_or_default(),
                record.review_reason.clone().unwrap_or_default(),
                (row.removed || record.removed).to_string(),
                kiana_json::stringify_native(
                    &serde_json::to_value(&record.prior_attempts)
                        .map_err(|error| BatchError::State(error.to_string()))?,
                ),
                record.result_source_path.clone().unwrap_or_default(),
                record.result_source_version.clone().unwrap_or_default(),
                record
                    .claimed_result_input_version
                    .clone()
                    .unwrap_or_default(),
                if record.result_source_version.is_some() {
                    "no_snapshot".into()
                } else {
                    "unknown".into()
                },
                record
                    .source_prior_review_reason
                    .clone()
                    .unwrap_or_default(),
            ];
            lines.push(
                fields
                    .iter()
                    .map(|field| csv_escape(field))
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        Ok(lines.join("\n") + "\n")
    }
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
