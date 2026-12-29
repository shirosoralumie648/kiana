//! Preserved local receipt snapshots.
use super::*;

/// A frozen receipt and the exact brief it described. The identifier is local
/// to this ticket; it does not claim that any later run was caused by feedback.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct HistoricalReceipt {
    pub(super) id: String,
    pub(super) objective: String,
    pub(super) acceptance_criteria: Vec<String>,
    pub(super) receipt: Receipt,
}

impl Ticket {
    pub(super) fn archive_receipt(&mut self, replacement: Option<&Receipt>) {
        let Some(receipt) = self
            .receipt
            .as_ref()
            .filter(|old| Some(*old) != replacement)
        else {
            return;
        };
        self.receipt_history.push(HistoricalReceipt {
            id: uuid::Uuid::new_v4().to_string(),
            objective: self.objective.clone(),
            acceptance_criteria: self.acceptance_criteria.clone(),
            receipt: receipt.clone(),
        });
    }
}

pub(super) fn valid<'a>(
    ticket: &'a Ticket,
    version: u32,
    ids: &mut std::collections::HashSet<&'a str>,
) -> bool {
    (ticket.receipt_history.is_empty() || version >= 10)
        && ticket.receipt_history.iter().all(|old| {
            valid_offer(&old.id)
                && ids.insert(old.id.as_str())
                && validate_brief(&old.objective, &old.acceptance_criteria).is_ok()
                && old.receipt.valid(old.acceptance_criteria.len(), version)
        })
}
