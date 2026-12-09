use kiana_session::subagent::work::WorkEvidence;
use kiana_session::subagent::work_store::WorkHeader;
use kiana_session::work_d0::ledger::WorkLedgerV3;
use kiana_session::work_engine::{WorkEngineRecord, project_record_receipts};
use kiana_session_core::work_protocol::WireState;
use kiana_session_core::work_protocol::foreground::ReceiptStatus;
use kiana_tui::sanitizer::sanitize_single_line;

fn evidence(header: &WorkHeader) -> impl Iterator<Item = (&str, &WorkEvidence)> {
    header.runs.iter().flat_map(|(run_id, run)| {
        run.terminal_result().into_iter().flat_map(move |result| {
            result
                .evidence
                .iter()
                .map(move |item| (run_id.as_str(), item))
        })
    })
}

pub(super) fn latest_receipt_status(
    header: Option<&WorkHeader>,
    current: Option<&WorkLedgerV3>,
) -> Option<WireState<ReceiptStatus>> {
    project_record_receipts(current, header, "")
        .pop()
        .map(|receipt| receipt.status)
}

pub(super) fn evidence_lines(record: Option<&WorkEngineRecord>) -> Vec<String> {
    let Some(record) = record else {
        return vec!["Select a Work to inspect evidence.".into()];
    };
    let mut lines: Vec<_> = record
        .legacy
        .iter()
        .flat_map(evidence)
        .map(|(run, item)| {
            let digest = digest_prefix(&item.output_sha256);
            sanitize_single_line(&format!(
                "{run}#{} · {} · {} · {digest}",
                item.seq, item.tool, item.status
            ))
        })
        .collect();
    if lines.is_empty() {
        lines.push("No tool evidence recorded for this Work.".into());
    }
    lines
}

pub(super) fn digest_prefix(value: &str) -> String {
    value.chars().take(12).collect()
}

pub(super) fn receipt_lines(record: Option<&WorkEngineRecord>) -> Vec<String> {
    let Some(record) = record else {
        return vec!["Select a Work to inspect receipts.".into()];
    };
    let objective = super::work_objective(record).unwrap_or_default();
    let mut lines: Vec<_> =
        project_record_receipts(record.current.as_ref(), record.legacy.as_ref(), objective)
            .into_iter()
            .map(|receipt| {
                let status = match &receipt.status {
                    WireState::Known(status) => status.as_str(),
                    WireState::UnsupportedState(status) => status,
                };
                sanitize_single_line(&format!(
                    "{} · {} · {status} · {}",
                    receipt.run_id, receipt.summary, receipt.receipt_id
                ))
            })
            .collect();
    if lines.is_empty() {
        lines.push("No receipts recorded for this Work.".into());
    }
    lines
}
