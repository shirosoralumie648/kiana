//! The permission choices shown when approving a session plan.

use kiana_ext_api::ui::{PlanApprovalChoice, PlanApprovalRequest};
use kiana_tui::text::truncate_to_width;

use super::modal::ModalKey;

const CHOICES: &[(PlanApprovalChoice, &str)] = &[
    (PlanApprovalChoice::AcceptAuto, "Yes, auto-accept edits"),
    (
        PlanApprovalChoice::AcceptManual,
        "Yes, manually approve edits",
    ),
    (PlanApprovalChoice::KeepPlanning, "No, keep planning"),
];

pub struct PlanApprovalDialog {
    choices: &'static [(PlanApprovalChoice, &'static str)],
    selected: usize,
}

impl PlanApprovalDialog {
    pub fn new(request: PlanApprovalRequest) -> Self {
        let (choices, default) = if request.strict {
            (&CHOICES[1..], PlanApprovalChoice::KeepPlanning)
        } else {
            (CHOICES, request.default_choice)
        };
        let selected = choices
            .iter()
            .position(|(choice, _)| *choice == default)
            .unwrap_or(choices.len() - 1);
        Self { choices, selected }
    }

    pub fn handle_key(&mut self, key: ModalKey) -> Option<PlanApprovalChoice> {
        match key {
            ModalKey::Up => self.selected = self.selected.saturating_sub(1),
            ModalKey::Down => self.selected = (self.selected + 1).min(self.choices.len() - 1),
            ModalKey::Enter => return Some(self.choices[self.selected].0),
            ModalKey::Escape => return Some(PlanApprovalChoice::KeepPlanning),
            _ => {}
        }
        None
    }

    pub fn render_lines(&self, width: usize) -> Vec<String> {
        std::iter::once("Approve this plan?".to_string())
            .chain(self.choices.iter().enumerate().map(|(index, (_, label))| {
                let cursor = if index == self.selected { "›" } else { " " };
                format!("{cursor} {label}")
            }))
            .chain(std::iter::once(
                "↑/↓ Move · Enter Select · Esc Cancel".to_string(),
            ))
            .map(|line| truncate_to_width(&line, width, "...", false))
            .collect()
    }
}
