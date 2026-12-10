//! Shared search, selection and preview for cockpit commands.

use kiana_ai::types::ModelThinkingLevel;
use kiana_tui::components::input::{Input, InputOptions};
use kiana_tui::fuzzy::fuzzy_match;
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::keys::matches_key;
use kiana_tui::text::truncate_to_width;
use kiana_tui::theme::{ThemeBg, ThemeColor};
use kiana_tui::tui::{Component, Focusable};

use super::model_manager::ModelManager;
use super::{fit_line, paint_bg, paint_fg};
use crate::workbench::operations::i18n::{Locale, MessageKey};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    OpenModels,
    OpenThemes,
    SelectModel {
        reference: String,
        thinking: Option<ModelThinkingLevel>,
    },
    SelectTheme(String),
    Command(&'static str),
    Diff,
    ReleaseNotes,
}

pub(crate) struct Entry {
    pub action: Action,
    pub label: String,
    pub detail: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InputEffect {
    None,
    Close,
    Preview(Option<Action>),
    Run(Action),
}

pub(crate) struct CommandPalette {
    input: Input,
    entries: Vec<Entry>,
    matches: Vec<usize>,
    selected: usize,
    title: MessageKey,
    locale: Locale,
    max_entries: usize,
    models: Option<ModelManager>,
}

impl CommandPalette {
    pub fn new(locale: Locale, title: MessageKey, entries: Vec<Entry>, rows: usize) -> Self {
        let matches = (0..entries.len()).collect();
        let input = Input::new(InputOptions {
            prompt: Some("/ ".into()),
            placeholder: Some(locale.text(MessageKey::CockpitPaletteSearch)),
            ..Default::default()
        });
        let mut palette = Self {
            input,
            entries,
            matches,
            selected: 0,
            title,
            locale,
            max_entries: 1,
            models: matches!(title, MessageKey::CockpitPaletteModel)
                .then(|| ModelManager::new(locale)),
        };
        palette.resize(rows);
        palette
    }

    pub fn resize(&mut self, rows: usize) {
        let reserved = if self.models.is_some() { 8 } else { 5 };
        self.max_entries = rows.saturating_sub(reserved).clamp(1, 12);
    }

    fn selected_action(&self) -> Option<Action> {
        self.matches
            .get(self.selected)
            .map(|&index| self.entries[index].action.clone())
    }

    fn filter(&mut self) {
        let query = self.input.get_value().trim().trim_start_matches('/');
        let mut matches: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let label = fuzzy_match(query, &entry.label);
                let detail = fuzzy_match(query, &entry.detail);
                [label, detail]
                    .into_iter()
                    .filter(|hit| hit.matches)
                    .map(|hit| hit.score)
                    .min_by(f64::total_cmp)
                    .map(|score| (index, score))
            })
            .collect();
        matches.sort_by(|left, right| left.1.total_cmp(&right.1));
        self.matches = matches.into_iter().map(|(index, _)| index).collect();
        self.selected = 0;
    }

    pub fn handle_input(&mut self, data: &str) -> InputEffect {
        self.update_models();
        if matches_key(data, "escape") || get_keybindings().matches(data, "app.cockpit.palette") {
            return InputEffect::Close;
        }
        let selected = self.selected_action();
        if let Some(models) = &mut self.models
            && models.handle_input(data, selected.as_ref(), self.input.get_value())
        {
            return InputEffect::Preview(selected);
        }
        if matches_key(data, "enter") {
            return self
                .selected_action()
                .map(|mut action| {
                    if let (Action::SelectModel { thinking, .. }, Some(models)) =
                        (&mut action, &self.models)
                    {
                        *thinking = Some(models.requested_effort());
                    }
                    action
                })
                .map_or(InputEffect::None, InputEffect::Run);
        }
        let previous = self.selected_action();
        if matches_key(data, "up") {
            self.selected = self.selected.saturating_sub(1);
        } else if matches_key(data, "down") {
            self.selected = (self.selected + 1).min(self.matches.len().saturating_sub(1));
        } else {
            let query = self.input.get_value().to_owned();
            self.input.handle_input(data);
            if self.input.get_value() != query {
                self.filter();
            }
        }
        let selected = self.selected_action();
        if selected == previous {
            InputEffect::None
        } else {
            InputEffect::Preview(selected)
        }
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.input.set_focused(focused);
    }

    pub fn render(&mut self, width: usize) -> Vec<String> {
        self.update_models();
        let body = width.saturating_sub(2);
        let row = |text: &str| {
            paint_bg(
                ThemeBg::IslandBg,
                &format!(" {} ", truncate_to_width(text, body, "…", true)),
            )
        };
        let heading = fit_line(&self.locale.text(self.title), body);
        let mut lines = vec![row(&paint_fg(ThemeColor::DecisionAccent, &heading))];
        if let Some(search) = self.input.render(body).first() {
            lines.push(row(search));
        }
        let start = self
            .selected
            .saturating_add(1)
            .saturating_sub(self.max_entries);
        for (position, &index) in self
            .matches
            .iter()
            .enumerate()
            .skip(start)
            .take(self.max_entries)
        {
            let entry = &self.entries[index];
            let selected = position == self.selected;
            let marker = if selected { '›' } else { ' ' };
            let source = self
                .models
                .as_ref()
                .and_then(|manager| manager.source(&entry.action));
            let marker = source.map_or_else(
                || marker.to_string(),
                |source| format!("{marker} [{source}]"),
            );
            let label = if width >= 45 && !entry.detail.is_empty() {
                format!("{marker} {}  ·  {}", entry.label, entry.detail)
            } else {
                format!("{marker} {}", entry.label)
            };
            let label = fit_line(&label, body);
            if selected {
                lines.push(row(&paint_fg(ThemeColor::DecisionAccent, &label)));
            } else {
                lines.push(row(&label));
            }
        }
        if self.matches.is_empty() {
            lines.push(row(&fit_line(
                &self.locale.text(MessageKey::CockpitPaletteEmpty),
                body,
            )));
        }
        if let Some(models) = &self.models {
            let selected = self.selected_action();
            lines.push(row(&fit_line(&models.detail(selected.as_ref()), body)));
            if let Some(status) = models.status() {
                lines.push(row(&fit_line(status, body)));
            }
            lines.push(row(&fit_line(models.help(), body)));
        }
        lines.push(row(&fit_line(
            &self.locale.text(MessageKey::CockpitPaletteKeys),
            body,
        )));
        lines
    }

    fn update_models(&mut self) {
        let previous = self.selected_action();
        if let Some(models) = &mut self.models
            && models.update(&mut self.entries)
        {
            self.filter();
            if let Some(index) = self
                .matches
                .iter()
                .position(|&index| previous.as_ref() == Some(&self.entries[index].action))
            {
                self.selected = index;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_tui::text::visible_width;

    #[test]
    fn matches_action_label_and_command_and_handles_legacy_keys() {
        let entries = vec![
            Entry {
                action: Action::OpenModels,
                label: "切换模型".into(),
                detail: "/model".into(),
            },
            Entry {
                action: Action::Command("/context inspect"),
                label: "查看上下文".into(),
                detail: "/context inspect".into(),
            },
        ];
        let mut palette =
            CommandPalette::new(Locale::ZhCn, MessageKey::CockpitPalette, entries, 20);
        assert_eq!(
            palette.handle_input("\x1b[B"),
            InputEffect::Preview(Some(Action::Command("/context inspect")))
        );
        assert_eq!(
            palette.handle_input("模型"),
            InputEffect::Preview(Some(Action::OpenModels))
        );
        assert_eq!(
            palette.handle_input("\r"),
            InputEffect::Run(Action::OpenModels)
        );
        assert_eq!(palette.handle_input("\x1b"), InputEffect::Close);
        assert!(
            palette
                .render(18)
                .iter()
                .all(|line| visible_width(line) <= 18)
        );
    }

    #[test]
    fn model_palette_filters_entries_and_cycles_preflight_effort() {
        let entries = ["openai/seed", "local/gateway"].map(|reference| Entry {
            action: Action::SelectModel {
                reference: reference.into(),
                thinking: None,
            },
            label: reference.into(),
            detail: reference.into(),
        });
        let mut palette = CommandPalette::new(
            Locale::En,
            MessageKey::CockpitPaletteModel,
            Vec::from(entries),
            20,
        );
        let selected = Action::SelectModel {
            reference: "local/gateway".into(),
            thinking: None,
        };
        assert_eq!(
            palette.handle_input("local"),
            InputEffect::Preview(Some(selected.clone()))
        );
        assert_eq!(
            palette.handle_input("\t"),
            InputEffect::Preview(Some(selected.clone()))
        );
        let rendered = palette.render(80).join("\n");
        assert!(rendered.contains("Requested effort minimal"));
        assert!(rendered.contains("Ctrl+D discover"));
        assert!(!rendered.contains("openai/seed"));
        for (key, expected) in [
            ("\x1b[Z", "off"),
            ("\x1bu", "max"),
            ("\x1bu", "off"),
            ("\t", "minimal"),
        ] {
            assert_eq!(
                palette.handle_input(key),
                InputEffect::Preview(Some(selected.clone()))
            );
            assert!(
                palette
                    .render(80)
                    .join("\n")
                    .contains(&format!("Requested effort {expected}"))
            );
        }
        assert_eq!(
            palette.handle_input("\r"),
            InputEffect::Run(Action::SelectModel {
                reference: "local/gateway".into(),
                thinking: Some(ModelThinkingLevel::Minimal),
            })
        );
    }
    #[test]
    fn palette_close_respects_the_configured_binding() {
        use kiana_tui::keybindings::{KeybindingsManager, set_keybindings};

        let overrides = [("app.cockpit.palette".to_string(), "alt+x".into())]
            .into_iter()
            .collect();
        set_keybindings(KeybindingsManager::new(
            kiana_config::keybindings::keybindings().clone(),
            overrides,
        ));
        let mut palette =
            CommandPalette::new(Locale::En, MessageKey::CockpitPalette, Vec::new(), 20);

        assert_ne!(palette.handle_input("\x0b"), InputEffect::Close);
        assert_ne!(palette.handle_input("\x1bk"), InputEffect::Close);
        assert_eq!(palette.handle_input("\x1bx"), InputEffect::Close);
        assert_eq!(palette.handle_input("\x1b"), InputEffect::Close);
    }
}
