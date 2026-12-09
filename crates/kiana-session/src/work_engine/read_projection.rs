//! Projects persisted Work tool receipts into the common control-plane view.

use kiana_session_core::work_protocol::{foreground::ReceiptStatus, partitions::Receipt};
use serde_json::json;

use crate::subagent::work_store::WorkHeader;
use crate::work_d0::canonical_json_digest;
use crate::work_d0::ledger::{RunTerminalOutcome, WorkLedgerV3};

/// Projects receipts from a Work record in completion order, including adopted evidence.
pub fn project_record_receipts(
    current: Option<&WorkLedgerV3>,
    legacy: Option<&WorkHeader>,
    objective: &str,
) -> Vec<Receipt> {
    let mut receipts = legacy.map_or_else(Vec::new, |work| project_work_receipts(work, objective));
    if let Some(receipt) = current.and_then(|work| project_terminal_receipt(work, objective))
        && !receipts.iter().any(|item| item.run_id == receipt.run_id)
    {
        receipts.push(receipt);
    }
    receipts
}

/// Reads genuine tool execution records retained in the Work ledger, in completion order.
fn project_work_receipts(work: &WorkHeader, objective: &str) -> Vec<Receipt> {
    let mut receipts = Vec::new();
    for (run_id, run) in &work.runs {
        let Some(result) = run.terminal_result() else {
            continue;
        };
        for evidence in &result.evidence {
            let status = match evidence.status.as_str() {
                "succeeded" => ReceiptStatus::Completed,
                "partial" => ReceiptStatus::Partial,
                "failed" => ReceiptStatus::Failed,
                "cancelled" => ReceiptStatus::Cancelled,
                _ => ReceiptStatus::Interrupted,
            };
            let receipt_id = evidence
                .signed_receipt
                .as_ref()
                .filter(|signed| !signed.receipt_id.is_empty())
                .map(|signed| signed.receipt_id.clone())
                .unwrap_or_else(|| {
                    format!(
                        "receipt:{}",
                        canonical_json_digest(&json!([work.work_uid, run_id, evidence.seq]))
                            .as_str()
                    )
                });
            let evidence_ref = canonical_json_digest(&json!([run_id, evidence.seq]));
            let finished_at_ms = evidence
                .signed_receipt
                .as_ref()
                .map_or(result.finished_at_ms, |signed| signed.timestamp_ms);
            let mut unknowns = Vec::new();
            if evidence.status == "unknown" {
                unknowns.push("Tool execution outcome was not recorded.".to_string());
            }
            let mut limitations = Vec::new();
            if evidence.output.is_none() {
                limitations.push("The tool output was not retained.".to_string());
            }
            if evidence.signed_receipt.is_none() {
                limitations.push("This tool execution has no recorded signature.".to_string());
            }
            receipts.push((
                finished_at_ms,
                result.finished_at_ms,
                run_id,
                evidence.seq,
                Receipt {
                    receipt_id,
                    work_uid: work.work_uid.clone(),
                    run_id: run_id.clone(),
                    status: status.into(),
                    objective: objective.into(),
                    summary: evidence.tool.clone(),
                    artifact_refs: Vec::new(),
                    evidence_refs: vec![evidence_ref.0],
                    unknowns,
                    limitations,
                    started_at_ms: result.started_at_ms,
                    finished_at_ms,
                },
            ));
        }
    }
    receipts.sort_by(|left, right| {
        (left.0, left.1, left.2, left.3).cmp(&(right.0, right.1, right.2, right.3))
    });
    receipts
        .into_iter()
        .map(|(_, _, _, _, receipt)| receipt)
        .collect()
}

/// Projects a committed v3 terminal outcome, which can exist without legacy tool receipts.
fn project_terminal_receipt(work: &WorkLedgerV3, objective: &str) -> Option<Receipt> {
    let terminal = work.run_terminal.as_ref()?;
    let (status, summary) = match terminal.outcome {
        RunTerminalOutcome::Success if work.control.budget.accepted_partial => {
            (ReceiptStatus::Partial, "Partial work was accepted.")
        }
        RunTerminalOutcome::Success => (ReceiptStatus::Completed, "The run completed."),
        RunTerminalOutcome::Failed => (ReceiptStatus::Failed, "The run failed."),
        RunTerminalOutcome::Cancelled => (ReceiptStatus::Cancelled, "The run was cancelled."),
        RunTerminalOutcome::Suspended => (ReceiptStatus::Interrupted, "The run was suspended."),
        RunTerminalOutcome::TimedOut => (ReceiptStatus::Interrupted, "The run timed out."),
        RunTerminalOutcome::Skipped => (ReceiptStatus::Interrupted, "The run was skipped."),
    };
    let identity = canonical_json_digest(&json!([work.work_uid, terminal.run_id]));
    Some(Receipt {
        receipt_id: format!("terminal:{}", identity.as_str()),
        work_uid: work.work_uid.0.clone(),
        run_id: terminal.run_id.0.clone(),
        status: status.into(),
        objective: objective.into(),
        summary: summary.into(),
        artifact_refs: Vec::new(),
        evidence_refs: Vec::new(),
        unknowns: vec!["The v3 terminal record has no execution timestamps.".into()],
        limitations: vec![
            "This receipt records the run outcome, without per-tool attestations.".into(),
        ],
        started_at_ms: 0,
        finished_at_ms: 0,
    })
}
