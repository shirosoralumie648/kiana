use kiana_tui::keys::{Key, matches_key};
use kiana_tui::text::truncate_to_width;
use kiana_tui::tui::{Component, Focusable};

/// Scrollable display for a snapshot that has already been formatted by its owner.
pub(crate) struct StatusDialog {
    title: &'static str,
    rows: Vec<String>,
    offset: usize,
    page_size: usize,
    close: Box<dyn Fn()>,
    focused: bool,
}

impl StatusDialog {
    pub(crate) fn new(
        title: &'static str,
        rows: Vec<String>,
        page_size: usize,
        close: impl Fn() + 'static,
    ) -> Self {
        Self {
            title,
            rows,
            offset: 0,
            page_size: page_size.max(1),
            close: Box::new(close),
            focused: false,
        }
    }
}

impl Component for StatusDialog {
    fn render(&mut self, width: usize) -> Vec<String> {
        let rows = self.rows.iter().skip(self.offset).take(self.page_size);
        if matches!(&self.rows[..], [row] if row.starts_with("No ") && row.ends_with(" found")) {
            return rows
                .map(|row| truncate_to_width(row, width, "…", false))
                .collect();
        }
        std::iter::once(self.title)
            .chain(rows.map(String::as_str))
            .chain(std::iter::once("Esc close"))
            .map(|line| truncate_to_width(line, width, "…", false))
            .collect()
    }

    fn handle_input(&mut self, key: &str) {
        if matches_key(key, Key::ESCAPE) {
            (self.close)();
        } else if matches_key(key, Key::UP) {
            self.offset = self.offset.saturating_sub(1);
        } else if matches_key(key, Key::DOWN) {
            self.offset = (self.offset + 1).min(self.rows.len().saturating_sub(self.page_size));
        }
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl Focusable for StatusDialog {
    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn focused(&self) -> bool {
        self.focused
    }
}
