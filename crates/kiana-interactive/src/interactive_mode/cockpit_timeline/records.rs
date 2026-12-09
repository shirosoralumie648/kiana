use std::cell::RefCell;
use std::rc::Rc;

use kiana_ai::types::JsonValue;
use kiana_session::approval_broker::{ApprovalDecisionKind, parse_decision};
use kiana_session_core::session_manager::SessionEntry;

use crate::cockpit::decision_card::{DecisionCard, DecisionEvidence, DecisionPivot};
use crate::interactive_mode::InteractiveMode;
use crate::workbench::operations::i18n::MessageKey;

impl InteractiveMode {
    pub(in crate::interactive_mode) fn project_cockpit_entry(&self, entry: &SessionEntry) {
        let SessionEntry::Custom(custom) = entry else {
            return;
        };
        let card = match custom.custom_type.as_str() {
            "cockpit.decision" => custom.data.as_ref().and_then(structured_decision),
            "kiana.plan.state" => custom.data.as_ref().and_then(plan_decision),
            _ => parse_decision(entry).map(|decision| {
                let key = if decision.decision == ApprovalDecisionKind::Approved {
                    MessageKey::CockpitDecisionApproved
                } else {
                    MessageKey::CockpitDecisionDenied
                };
                DecisionCard {
                    conclusion: self.cockpit_locale().format(
                        key,
                        &[decision.reason.as_deref().unwrap_or(&decision.approval_id)],
                    ),
                    ..DecisionCard::default()
                }
            }),
        };
        if let Some(mut card) = card {
            if card.id.is_empty() {
                card.id.clone_from(&custom.id);
            }
            self.add_cockpit_decision(card);
        }
    }

    pub(in crate::interactive_mode) fn project_ephemeral_approval(
        &self,
        tool_name: &str,
        decision: &str,
        target: &str,
        reason: Option<&str>,
    ) {
        let key = if decision == "reject" {
            MessageKey::CockpitDecisionDenied
        } else {
            MessageKey::CockpitDecisionApproved
        };
        self.add_cockpit_decision(DecisionCard {
            conclusion: self
                .cockpit_locale()
                .format(key, &[if target.is_empty() { tool_name } else { target }]),
            rejected_alternatives: reason
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .into_iter()
                .collect(),
            ..DecisionCard::default()
        });
    }

    pub(crate) fn record_cockpit_steering(&mut self, text: &str) {
        let conclusion = self
            .cockpit_locale()
            .format(MessageKey::CockpitDecisionOverride, &[text]);
        self.add_cockpit_decision(DecisionCard {
            conclusion,
            ..DecisionCard::default()
        });
        self.request_render();
    }

    fn add_cockpit_decision(&self, card: DecisionCard) {
        let card = Rc::new(RefCell::new(card));
        {
            let mut inner = self.inner.borrow_mut();
            let timeline = &mut inner.workbench_ui.cockpit_timeline;
            timeline.open_cell = None;
            if !card.borrow().id.is_empty()
                && timeline
                    .cards
                    .iter()
                    .filter_map(std::rc::Weak::upgrade)
                    .any(|previous| previous.borrow().id == card.borrow().id)
            {
                return;
            }
            timeline.cards.push(Rc::downgrade(&card));
        }
        self.add_cockpit_timeline_card(card);
    }
}

fn structured_decision(data: &JsonValue) -> Option<DecisionCard> {
    let conclusion = data["summary"].as_str()?.trim();
    if conclusion.is_empty() {
        return None;
    }
    let evidence = data["evidence_refs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|reference| {
            let path = reference["path"].as_str()?.trim();
            if path.is_empty() {
                return None;
            }
            Some(DecisionEvidence {
                path: path.to_owned(),
                line: reference["start_line"].as_u64().filter(|line| *line != 0)?,
                stale: reference["stale"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    let rejected_alternatives = data["rejected_alternatives"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(JsonValue::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let pivot = data["pivot"]["attempt"]
        .as_u64()
        .zip(data["pivot"]["previous_failed_because"].as_str())
        .map(|(attempt, previous_failure)| DecisionPivot {
            attempt,
            previous_failure: previous_failure.to_owned(),
        });
    Some(DecisionCard {
        id: data["decision_id"].as_str().unwrap_or_default().to_owned(),
        conclusion: conclusion.to_owned(),
        rejected_alternatives,
        evidence,
        pivot,
        steerable: data["steerable"].as_bool().unwrap_or(false),
    })
}

fn plan_decision(data: &JsonValue) -> Option<DecisionCard> {
    let explanation = data["explanation"]
        .as_str()
        .and_then(super::first_nonempty_line)
        .or_else(|| {
            let steps = data["steps"].as_array()?;
            let next = steps
                .iter()
                .find(|step| step["status"] == "in_progress")
                .or_else(|| steps.iter().find(|step| step["status"] == "pending"))?;
            super::first_nonempty_line(next["step"].as_str()?)
        })?;
    Some(DecisionCard {
        conclusion: explanation,
        steerable: true,
        ..DecisionCard::default()
    })
}
