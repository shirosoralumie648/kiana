use kiana_session_core::work_protocol::{
    WireState,
    partitions::{FactState, FactVersion},
};

use super::{line, list, state};

/// Facts panel is opened via `/work facts` (no conflicting global F-key binding).
/// Display metadata carried alongside the shared, versioned fact row.
pub struct FactRow<'a> {
    pub fact: &'a FactVersion,
    pub confidence: Option<&'a str>,
    pub unknown_reason: Option<&'a str>,
    pub review_reason: Option<&'a str>,
}

pub struct FactListView<'a> {
    pub rows: &'a [FactRow<'a>],
    pub include_history: bool,
}

impl FactListView<'_> {
    pub fn render(&self) -> String {
        let mut rows = vec![if self.include_history {
            "Facts · Version history".into()
        } else {
            "Facts".into()
        }];
        for row in self.rows {
            let fact = row.fact;
            if fact.state == WireState::Known(FactState::Historical) && !self.include_history {
                continue;
            }
            let label = state(&fact.state, FactState::as_str);
            let confidence = row.confidence.map(line).unwrap_or_else(|| "Unknown".into());
            rows.push(format!(
                "{} · v{} · {label}\nConfidence (evidence grounding): {confidence}\nevidence_refs: {}",
                line(&fact.fact_id),
                fact.version,
                list(&fact.evidence_refs),
            ));
            match &fact.state {
                WireState::Known(FactState::Historical) => {
                    rows.push("Historical version. Use the current version as evidence.".into());
                }
                WireState::Known(FactState::Unknown) => {
                    let reason = row
                        .unknown_reason
                        .map(line)
                        .unwrap_or_else(|| "Unavailable".into());
                    rows.push(format!("UnknownReason: {reason}"));
                }
                _ => {}
            }
            if fact.needs_review {
                let reason = row.review_reason.map(line).unwrap_or_else(|| {
                    "Recheck this version against its source evidence before relying on it.".into()
                });
                rows.push(format!("NeedsReview: {reason}"));
            }
        }
        if rows.len() == 1 {
            rows.push("No facts in this view".into());
        }
        rows.join("\n")
    }
}
