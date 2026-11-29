use kiana_session_core::work_protocol::{
    foreground::ReceiptStatus,
    partitions::{ReadView, Receipt},
};

use super::{line, list, state};

/// Supplementary receipt metadata supplied by the ledger projection.
#[derive(Default)]
pub struct ReceiptAnnotations<'a> {
    pub source_version: Option<&'a str>,
    pub conclusion_kind: Option<&'a str>,
    pub facts: &'a [String],
    pub assumptions: &'a [String],
    pub unverified: &'a [String],
}

pub struct ReceiptCardView<'a> {
    pub receipt: Option<&'a ReadView<Receipt>>,
    pub annotations: ReceiptAnnotations<'a>,
}

impl ReceiptCardView<'_> {
    pub fn render(&self) -> String {
        let Some(read) = self.receipt else {
            return "Receipt: 未产生 / Not generated".into();
        };
        let receipt = &read.view;
        let notes = &self.annotations;
        let conclusion = match notes.conclusion_kind {
            Some(
                kind @ ("Delivered" | "PartiallyDelivered" | "Blocked" | "NeedsInput" | "Failed"
                | "Reverted" | "Cancelled"),
            ) => kind,
            Some(_) => "Unsupported state",
            None => "Unknown",
        };
        let status = state(&receipt.status, ReceiptStatus::as_str);
        let conclusion = match (status, conclusion) {
            ("Partial" | "Failed" | "Cancelled" | "Interrupted", "Delivered") => {
                format!("Unavailable · Conflicts with {status} status")
            }
            _ => conclusion.to_owned(),
        };
        let source_version = notes
            .source_version
            .map(line)
            .unwrap_or_else(|| "Unknown".into());
        format!(
            "Receipt\nreceipt_id: {}\nwork_uid: {}\nrun_id: {}\nstatus: {status}\n\
             objective: {}\nsummary: {}\nartifact_refs: {}\nevidence_refs: {}\n\
             unknowns: {}\nlimitations: {}\nstarted_at_ms: {}\nfinished_at_ms: {}\n\
             conclusion_kind: {conclusion}\nsource_version: {source_version}\nas_of_seq: {}\n\
             fact: {}\nassumption: {}\nunverified: {}",
            line(&receipt.receipt_id),
            line(&receipt.work_uid),
            line(&receipt.run_id),
            line(&receipt.objective),
            line(&receipt.summary),
            list(&receipt.artifact_refs),
            list(&receipt.evidence_refs),
            list(&receipt.unknowns),
            list(&receipt.limitations),
            receipt.started_at_ms,
            receipt.finished_at_ms,
            read.as_of_seq,
            list(notes.facts),
            list(notes.assumptions),
            list(notes.unverified),
        )
    }
}
