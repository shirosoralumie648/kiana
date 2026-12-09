use crate::render_core::i18n::Translator;
use kiana_tui::theme::{AutoTheme, SYSTEM_THEME_NAME, parse_auto_theme_setting};
use kiana_tui::{Component, SettingsList, Spacer, Text, TuiMouseEvent, TuiMouseEventResult};
use std::cell::RefCell;
use std::rc::Rc;

pub(super) fn theme_items(
    available_themes: &[String],
    current_theme: &str,
    translator: &Translator,
) -> Vec<kiana_tui::SelectItem> {
    available_themes
        .iter()
        .map(|name| {
            let label = format!(
                "{}{}",
                if name == current_theme { "✓ " } else { "  " },
                name
            );
            let mut item = kiana_tui::SelectItem::with_label(name.clone(), label);
            if name == SYSTEM_THEME_NAME {
                item =
                    item.with_description(translator.t("settings.theme.system_description", &[]));
            }
            item
        })
        .collect()
}

pub(super) const AUTOMATIC_THEME_VALUE: &str = "/";

pub(super) fn single_mode_theme_items(
    available_themes: &[String],
    current_theme: &str,
    translator: &Translator,
) -> Vec<kiana_tui::SelectItem> {
    let mut items = theme_items(available_themes, current_theme, translator);
    let system = items
        .iter()
        .position(|item| item.value == SYSTEM_THEME_NAME)
        .map(|index| items.remove(index));
    let mut result = Vec::new();
    if let Some(system) = system {
        result.push(system);
    }
    result.push(kiana_tui::SelectItem {
        value: AUTOMATIC_THEME_VALUE.to_string(),
        label: translator.t("settings.theme.automatic_label", &[]),
        description: Some(translator.t("settings.theme.automatic_description", &[])),
    });
    result.extend(items);
    result
}

pub(super) fn preferred_theme(
    available_themes: &[String],
    preferred: Option<&str>,
    fallback: &str,
) -> String {
    if let Some(preferred) = preferred
        && available_themes.iter().any(|theme| theme == preferred)
    {
        return preferred.to_string();
    }
    if available_themes.iter().any(|theme| theme == fallback) {
        return fallback.to_string();
    }
    available_themes
        .first()
        .cloned()
        .unwrap_or_else(|| fallback.to_string())
}

pub(super) fn default_automatic_themes(
    current_theme_setting: &str,
    available_themes: &[String],
) -> AutoTheme {
    if let Some(auto_theme) = parse_auto_theme_setting(Some(current_theme_setting)) {
        return auto_theme;
    }
    let current_fixed_theme = if current_theme_setting.contains('/') {
        None
    } else {
        Some(current_theme_setting)
    };
    let name = preferred_theme(available_themes, current_fixed_theme, SYSTEM_THEME_NAME);
    AutoTheme {
        light_theme: name.clone(),
        dark_theme: name,
    }
}

pub(super) struct AutomaticMenu {
    pub(super) title: Text,
    pub(super) line1: Text,
    pub(super) line2: Text,
    pub(super) settings_list: Rc<RefCell<SettingsList>>,
}

impl Component for AutomaticMenu {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        lines.extend(self.title.render(width));
        lines.extend(Spacer::new().render(width));
        lines.extend(self.line1.render(width));
        lines.extend(self.line2.render(width));
        lines.extend(Spacer::new().render(width));
        lines.extend(self.settings_list.borrow_mut().render(width));
        lines
    }

    fn handle_input(&mut self, data: &str) {
        self.settings_list.borrow_mut().handle_input(data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.y < 0 {
            return None;
        }
        let width = event.width;
        let mut offset = self.title.render(width).len() as isize;
        offset += Spacer::new().render(width).len() as isize;
        offset += self.line1.render(width).len() as isize;
        offset += self.line2.render(width).len() as isize;
        offset += Spacer::new().render(width).len() as isize;

        let mut settings_list = self.settings_list.borrow_mut();
        let height = settings_list.render(width).len() as isize;
        if event.y >= offset + height {
            return None;
        }
        if event.y < offset {
            return None;
        }
        let mut local = event.clone();
        local.y = event.y - offset;
        local.height = height.max(0) as usize;
        settings_list.handle_mouse(&local)
    }

    fn invalidate(&mut self) {
        self.title.invalidate();
        self.line1.invalidate();
        self.line2.invalidate();
        self.settings_list.borrow_mut().invalidate();
    }

    fn for_each_container_child(&self, f: &mut dyn FnMut(&dyn Component) -> bool) {
        if !f(&self.title) {
            return;
        }
        if !f(&self.line1) {
            return;
        }
        if !f(&self.line2) {
            return;
        }
        let settings_list = self.settings_list.borrow();
        let _ = f(&*settings_list);
    }

    fn for_each_container_child_mut(
        &mut self,
        f: &mut dyn FnMut(&mut (dyn Component + 'static)) -> bool,
    ) {
        if !f(&mut self.title) {
            return;
        }
        if !f(&mut self.line1) {
            return;
        }
        if !f(&mut self.line2) {
            return;
        }
        let mut settings_list = self.settings_list.borrow_mut();
        let _ = f(&mut *settings_list);
    }
}
