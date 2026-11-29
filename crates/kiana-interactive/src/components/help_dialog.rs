use kiana_tui::keys::{Key, matches_key};
use kiana_tui::text::{truncate_to_width, visible_width, wrap_text_with_ansi};
use kiana_tui::tui::{Component, Focusable};

pub(crate) struct HelpDialog {
    general: Vec<String>,
    commands: Vec<(String, String)>,
    commands_page: bool,
    query: String,
    offset: usize,
    page_size: usize,
    close: Box<dyn Fn()>,
    focused: bool,
}

impl HelpDialog {
    pub(crate) fn new(
        general: Vec<String>,
        mut commands: Vec<(String, String)>,
        query: &str,
        page_size: usize,
        close: impl Fn() + 'static,
    ) -> Self {
        commands.sort_by(|left, right| left.0.cmp(&right.0));
        Self {
            general,
            commands,
            commands_page: !query.is_empty(),
            query: query.to_owned(),
            offset: 0,
            page_size: page_size.max(1),
            close: Box::new(close),
            focused: false,
        }
    }

    fn rows(&self, width: usize) -> Vec<String> {
        if !self.commands_page {
            return self
                .general
                .iter()
                .map(|line| truncate_to_width(line, width, "…", false))
                .collect();
        }
        let query = self.query.to_lowercase();
        let mut rows: Vec<_> = self
            .commands
            .iter()
            .filter(|(name, description)| {
                name.to_lowercase().contains(query.trim_start_matches('/'))
                    || description.to_lowercase().contains(&query)
            })
            .flat_map(|(name, description)| {
                let command = format!("/{name}");
                let name_width = visible_width(&command);
                if name_width > width {
                    return wrap_text_with_ansi(&command, width.max(1));
                }
                let remaining = width.saturating_sub(name_width + 2);
                if remaining == 0 || description.is_empty() {
                    vec![command]
                } else {
                    vec![format!(
                        "{command}  {}",
                        truncate_to_width(description, remaining, "…", false)
                    )]
                }
            })
            .collect();
        if rows.is_empty() {
            rows.push(truncate_to_width(
                &format!("No commands match {:?}", self.query),
                width,
                "…",
                false,
            ));
        }
        rows
    }
}

impl Component for HelpDialog {
    fn render(&mut self, width: usize) -> Vec<String> {
        let page = if self.commands_page {
            "Commands"
        } else {
            "General"
        };
        let rows = self.rows(width);
        self.offset = self.offset.min(rows.len().saturating_sub(self.page_size));
        let mut lines = vec![format!("Help · {page}")];
        if self.commands_page {
            lines.push(truncate_to_width(
                &format!("Filter: {}", self.query),
                width,
                "…",
                false,
            ));
        }
        lines.extend(rows.into_iter().skip(self.offset).take(self.page_size));
        lines.push(truncate_to_width(
            "Tab switch · ↑↓ scroll · Esc close",
            width,
            "…",
            false,
        ));
        lines
    }

    fn handle_input(&mut self, key: &str) {
        if matches_key(key, Key::ESCAPE) {
            (self.close)();
        } else if matches_key(key, Key::TAB) {
            self.commands_page = !self.commands_page;
            self.offset = 0;
        } else if matches_key(key, Key::UP) {
            self.offset = self.offset.saturating_sub(1);
        } else if matches_key(key, Key::DOWN) {
            self.offset =
                (self.offset + 1).min(self.rows(usize::MAX).len().saturating_sub(self.page_size));
        } else if self.commands_page && matches_key(key, Key::BACKSPACE) {
            self.query.pop();
            self.offset = 0;
        } else if self.commands_page && key.chars().all(|ch| !ch.is_control()) {
            self.query.push_str(key);
            self.offset = 0;
        }
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl Focusable for HelpDialog {
    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn focused(&self) -> bool {
        self.focused
    }
}
