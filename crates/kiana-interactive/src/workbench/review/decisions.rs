use kiana_session::work_d0::intent::{IntentChange, IntentEdit, VersionedClause};
use kiana_session_core::work_protocol::{
    WireState,
    foreground::{DynamicRouting, LocalRepair, RoutingStrategy},
    partitions::{DecisionRecord, GoalContract, MustNotChangeKind},
};

use super::{line, list, state, text};

/// Read-only display text alongside a shared decisions.list record.
pub struct DecisionRow<'a> {
    pub record: &'a DecisionRecord,
    pub state: Option<&'a str>,
    pub explanation: Option<&'a str>,
}

pub struct DecisionsView<'a> {
    pub rows: &'a [DecisionRow<'a>],
    pub routing: Option<&'a DynamicRouting>,
    pub local_repair: Option<&'a LocalRepair>,
    pub goal_contract: Option<&'a GoalContract>,
    pub intent_history: &'a [IntentChange],
}

impl DecisionsView<'_> {
    pub fn render(&self) -> String {
        let mut rows = vec!["PM decisions · Read-only\nDecision ≠ Execution".into()];
        if let Some(routing) = self.routing {
            rows.push(format!(
                "Routing: {}",
                state(&routing.strategy, RoutingStrategy::as_str)
            ));
            if let Some(reason) = &routing.fallback_reason {
                rows.push(format!("Routing reason: {}", line(reason)));
            }
        }
        if let Some(repair) = self.local_repair {
            rows.push(format!(
                "LocalRepair · generation {} · scope: {}",
                repair.generation,
                list(&repair.scope)
            ));
        }
        if let Some(goal) = self.goal_contract {
            rows.push(format!(
                "GoalContract · intent_revision: {}\nobjective: {}",
                goal.intent_revision,
                line(&goal.objective)
            ));
            for constraint in &goal.must_not {
                let id = line(&constraint.constraint_id);
                let revision = constraint.intent_revision;
                match &constraint.change {
                    WireState::Known(MustNotChangeKind::Active) => {
                        let body = constraint
                            .constraint
                            .as_deref()
                            .map(line)
                            .unwrap_or_else(|| "Unavailable".into());
                        rows.push(format!("must_not {id} · r{revision}: {body}"));
                    }
                    WireState::Known(MustNotChangeKind::Tombstone) => {
                        rows.push(format!("IntentEdit · tombstone {id} · r{revision}"));
                    }
                    WireState::UnsupportedState(_) => {
                        rows.push(format!("must_not {id} · r{revision} · Unsupported state"));
                    }
                }
            }
        }
        rows.extend(self.intent_history.iter().map(render_intent_edit));
        rows.extend(self.rows.iter().map(render_decision));
        if !self.rows.is_empty() {
            rows.push("Quote to input · Steer from input".into());
        }
        rows.join("\n")
    }

    /// Returns text for the local composer. Sending and steering remain explicit user actions.
    pub fn quote_to_input(&self, index: usize) -> Option<String> {
        let row = self.rows.get(index)?;
        let quote = text(row.explanation.unwrap_or(&row.record.reason_code));
        Some(
            std::iter::once(format!("> PM decision {}", line(&row.record.decision_id)))
                .chain(quote.lines().map(|line| format!("> {line}")))
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    pub fn steer_to_input(&self, index: usize, direction: &str) -> Option<String> {
        let direction = text(direction);
        if direction.trim().is_empty() {
            return None;
        }
        self.quote_to_input(index)
            .map(|quote| format!("{quote}\n\n{}", direction.trim()))
    }
}

fn render_decision(row: &DecisionRow<'_>) -> String {
    let record = row.record;
    let status = match row.state {
        Some(
            status @ ("Proposed" | "Ready" | "Executing" | "Done" | "NeedsReview" | "Superseded"
            | "Abandoned"),
        ) => status,
        Some(_) => "Unsupported state",
        None => "Unknown",
    };
    format!(
        "{} · {status} · Work {} · round {}\nreason_code: {}\n{}\n\
         selected_refs: {}\nevidence_refs: {}\ndecided_at_ms: {}",
        line(&record.decision_id),
        line(&record.work_uid),
        record.round,
        line(&record.reason_code),
        line(row.explanation.unwrap_or("")),
        list(&record.selected_refs),
        list(&record.evidence_refs),
        record.decided_at_ms,
    )
}

fn render_intent_edit(change: &IntentChange) -> String {
    let action = match &change.edit {
        IntentEdit::Add { clause } => format!("Add {}", render_clause(clause)),
        IntentEdit::Delete { target } => format!("Delete {}", line(&target.0)),
        IntentEdit::Replace { target, next } => {
            format!("Replace {} with {}", line(&target.0), render_clause(next))
        }
    };
    format!(
        "IntentEdit · expected revision {} · {action}",
        change.expected.0
    )
}

fn render_clause(clause: &VersionedClause) -> String {
    match clause {
        VersionedClause::Clause { id, text } => format!("{}: {}", line(&id.0), line(text)),
        VersionedClause::MustNot { id, text } => {
            format!("must_not {}: {}", line(&id.0), line(text))
        }
    }
}
