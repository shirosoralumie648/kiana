use std::collections::BTreeSet;
use std::ops::Range;

use kiana_session::cockpit_projection::ContextControlSelection;
use kiana_tui::keys::matches_key;
use kiana_tui::text::wrap_text_with_ansi;
use kiana_tui::theme::ThemeColor;

use crate::workbench::operations::i18n::{Locale, MessageKey as Key};

use super::{ContextSummary, Line};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum ContextChoice {
    File(String),
    Memory(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextAction {
    Pin,
    Exclude,
    Reset,
}

impl ContextAction {
    pub(crate) fn from_key(data: &str) -> Option<Self> {
        [("p", Self::Pin), ("x", Self::Exclude), ("r", Self::Reset)]
            .into_iter()
            .find_map(|(key, action)| matches_key(data, key).then_some(action))
    }
}

#[derive(Default)]
pub(super) struct ContextChoices {
    rows: Vec<(ContextChoice, bool)>,
    selected: usize,
    reveal: bool,
}

impl ContextChoices {
    pub(super) fn update(
        &mut self,
        summary: Option<&ContextSummary>,
        files: &BTreeSet<String>,
        controls: &ContextControlSelection,
    ) {
        let mut memories = controls.excluded_memory.clone();
        memories.extend(
            summary
                .into_iter()
                .flat_map(|summary| &summary.report.buckets)
                .flat_map(|bucket| &bucket.items)
                .filter(|item| item.excludable == Some(true))
                .filter_map(|item| item.id.clone()),
        );
        let rows: Vec<_> = files
            .union(&controls.pins)
            .map(|path| {
                (
                    ContextChoice::File(path.clone()),
                    controls.pins.contains(path),
                )
            })
            .chain(memories.into_iter().map(|id| {
                let excluded = controls.excluded_memory.contains(&id);
                (ContextChoice::Memory(id), excluded)
            }))
            .collect();
        let selected = self
            .selected()
            .and_then(|(previous, _)| rows.iter().position(|(choice, _)| choice == previous));
        self.selected = selected.unwrap_or(self.selected.min(rows.len().saturating_sub(1)));
        self.rows = rows;
    }

    pub(super) fn selected(&self) -> Option<&(ContextChoice, bool)> {
        self.rows.get(self.selected)
    }

    pub(super) fn reveal_selected(&mut self) {
        self.reveal = true;
    }

    pub(super) fn step(&mut self, delta: isize) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.rows.len() - 1);
        self.reveal_selected();
        true
    }

    pub(super) fn render(
        &mut self,
        locale: Locale,
        width: usize,
    ) -> (Vec<Line>, Option<Range<usize>>) {
        if self.rows.is_empty() {
            return (Vec::new(), None);
        }
        let hint = locale.text(Key::InspectorContextControls);
        let mut lines: Vec<_> = wrap_text_with_ansi(&hint, width)
            .into_iter()
            .map(|text| Line::new(text, ThemeColor::Muted))
            .collect();
        let reveal = std::mem::take(&mut self.reveal);
        let mut selected = None;
        for (index, (choice, active)) in self.rows.iter().enumerate() {
            let (key, item) = match (choice, active) {
                (ContextChoice::File(path), false) => (Key::InspectorContextFile, path),
                (ContextChoice::File(path), true) => (Key::InspectorContextPinned, path),
                (ContextChoice::Memory(id), false) => (Key::InspectorContextMemory, id),
                (ContextChoice::Memory(id), true) => (Key::InspectorContextExcluded, id),
            };
            let (cursor, color) = if self.selected == index {
                ("▸", ThemeColor::Accent)
            } else {
                (" ", ThemeColor::Text)
            };
            let first = lines.len();
            let text = format!("{cursor} {}", locale.format(key, &[item]));
            lines.extend(
                wrap_text_with_ansi(&text, width)
                    .into_iter()
                    .map(|text| Line::new(text, color)),
            );
            if reveal && self.selected == index {
                selected = Some(first..lines.len());
            }
        }
        (lines, selected)
    }
}
