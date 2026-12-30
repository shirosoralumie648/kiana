//! Shared, searchable help overlay for the Agent and Work terminals.
use super::{Editor, locale::Locale, matches_key, style::*};
use kiana_tui::text::{visible_width, wrap_text_with_ansi};
use std::cell::Cell;

struct Item {
    group: &'static str,
    key: &'static str,
    description: &'static str,
    agent: bool,
    work: bool,
}

const ITEMS: &[Item] = &[
    Item {
        group: "native.help.group.general",
        key: "/help · ?",
        description: "native.help.item.open",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.general",
        key: "Ctrl+Tab · F12 · Ctrl+6",
        description: "native.help.item.tabs",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.general",
        key: "Ctrl+P · Alt+K",
        description: "native.help.item.commands",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.general",
        key: "native.help.key.mouse",
        description: "native.help.item.mouse",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.chat",
        key: "Enter · Ctrl+J",
        description: "native.help.item.send",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.chat",
        key: "Ctrl+R · Ctrl+S",
        description: "native.help.item.history",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.chat",
        key: "Ctrl+Z · Alt+Z",
        description: "native.help.item.undo",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.chat",
        key: "Ctrl+U · Ctrl+K",
        description: "native.help.item.clear",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.chat",
        key: "Tab · Enter",
        description: "native.help.item.file_suggestions",
        agent: true,
        work: false,
    },
    Item {
        group: "native.help.group.chat",
        key: "Tab",
        description: "native.help.item.ultra",
        agent: true,
        work: false,
    },
    Item {
        group: "native.help.group.running",
        key: "Enter · Tab",
        description: "native.help.item.append",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.running",
        key: "Esc · Ctrl+Q",
        description: "native.help.item.stop",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.running",
        key: "Ctrl+O · Ctrl+↑↓",
        description: "native.help.item.tool_output",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.permissions",
        key: "Shift+Tab",
        description: "native.help.item.permission_mode",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.permissions",
        key: "/permissions",
        description: "native.help.item.permission_panel",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.sessions",
        key: "Ctrl+G",
        description: "native.help.item.chats",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.sessions",
        key: "Ctrl+C",
        description: "native.help.item.quit",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.sessions",
        key: "/new · /resume",
        description: "native.help.item.resume",
        agent: true,
        work: false,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "Ctrl+T",
        description: "native.help.item.files",
        agent: true,
        work: false,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "native.help.key.paste",
        description: "native.help.item.paste",
        agent: true,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "Ctrl+V",
        description: "native.help.item.image",
        agent: true,
        work: false,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/copy",
        description: "native.help.item.copy",
        agent: true,
        work: false,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/model · /ultra",
        description: "native.help.item.model",
        agent: true,
        work: false,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "Ctrl+X · Alt+1/2/3",
        description: "native.help.item.sections",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/next · F9",
        description: "native.help.item.next",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "Ctrl+F · PgUp/PgDn",
        description: "native.help.item.find",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "Home · End",
        description: "native.help.item.ends",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "native.help.key.mention",
        description: "native.help.item.mention",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/work agenda · /work personal",
        description: "native.help.item.agenda",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/model · /runtime · /cost",
        description: "native.help.item.runtime",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "F7 P/M · /pmp skills",
        description: "native.help.item.pmp",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/owners · /refine · /adopt",
        description: "native.help.item.division",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/new · /design",
        description: "native.help.item.design",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "F5 A/T/K",
        description: "native.help.item.members",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "F4 R/N/E/D",
        description: "native.help.item.flows",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "F4 Enter S",
        description: "native.help.item.work_package",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "native.help.key.steps",
        description: "native.help.item.steps",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "F2 Enter · /tasks",
        description: "native.help.item.tasks",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/approvals",
        description: "native.help.item.approvals",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/dispatch",
        description: "native.help.item.dispatch",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "native.help.key.ticket",
        description: "native.help.item.ticket",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "native.help.key.review",
        description: "native.help.item.review",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "native.help.key.handoff",
        description: "native.help.item.handoff",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "F6 · F6 A/E/Y/V",
        description: "native.help.item.connections",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "native.help.key.link",
        description: "native.help.item.link",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "native.help.key.project_dir",
        description: "native.help.item.project_dir",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/work portfolio · /work incoming",
        description: "native.help.item.portfolio",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/web · /web stop",
        description: "native.help.item.web",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "/quit",
        description: "native.help.item.quit_desk",
        agent: false,
        work: true,
    },
    Item {
        group: "native.help.group.this_tab",
        key: "kiana work --classic",
        description: "native.help.item.classic",
        agent: false,
        work: true,
    },
];

pub(crate) struct Help {
    work: bool,
    context: Vec<Item>,
    locale: Locale,
    query: Editor,
    offset: Cell<usize>,
    capacity: Cell<usize>,
    width: Cell<usize>,
}

impl Help {
    #[cfg(test)]
    fn new(work: bool) -> Self {
        Self::localized(work, Locale::default())
    }

    pub(crate) fn localized(work: bool, locale: Locale) -> Self {
        Self {
            work,
            context: Vec::new(),
            locale,
            query: Editor::default(),
            offset: Cell::new(0),
            capacity: Cell::new(1),
            width: Cell::new(80),
        }
    }

    pub(crate) fn with_context(
        mut self,
        group: &'static str,
        keys: Vec<(&'static str, &'static str)>,
    ) -> Self {
        self.context = keys
            .into_iter()
            .map(|(key, description)| Item {
                group,
                key,
                description,
                agent: !self.work,
                work: self.work,
            })
            .collect();
        self
    }

    fn max_offset(&self) -> usize {
        self.lines()
            .len()
            .saturating_sub(self.capacity.get().max(1))
    }

    pub(crate) fn scroll_up(&mut self) {
        self.offset
            .set(self.offset.get().saturating_sub(1).min(self.max_offset()));
    }

    pub(crate) fn scroll_down(&mut self) {
        self.offset
            .set(self.offset.get().saturating_add(1).min(self.max_offset()));
    }

    pub(crate) fn wheel(&mut self, gesture: super::mouse::Gesture) {
        match gesture {
            super::mouse::Gesture::Up => self.scroll_up(),
            super::mouse::Gesture::Down => self.scroll_down(),
            super::mouse::Gesture::Click => {}
        }
    }

    /// Returns true when the overlay should close.
    pub(crate) fn key(&mut self, key: &str) -> bool {
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            return true;
        }
        let page = self.capacity.get().max(1);
        if matches_key(key, "up") {
            self.scroll_up();
        } else if matches_key(key, "down") {
            self.scroll_down();
        } else if matches_key(key, "home") {
            self.offset.set(0);
        } else if matches_key(key, "end") {
            self.offset.set(self.max_offset());
        } else if matches_key(key, "pageUp") {
            self.offset.set(self.offset.get().saturating_sub(page));
        } else if matches_key(key, "pageDown") {
            self.offset.set(
                self.offset
                    .get()
                    .saturating_add(page)
                    .min(self.max_offset()),
            );
        } else {
            self.query.key(key);
            self.offset.set(0);
        }
        false
    }

    fn lines(&self) -> Vec<(bool, String)> {
        let query = self.query.text.to_lowercase();
        let mut lines = Vec::new();
        let mut last_group = "";
        let width = self.width.get().max(2);
        let items = self
            .context
            .iter()
            .chain(ITEMS)
            .filter(|item| if self.work { item.work } else { item.agent });
        let key_width = items
            .clone()
            .map(|item| visible_width(&self.key_label(item)))
            .max()
            .unwrap_or(0);
        for item in items {
            let key = self.key_label(item);
            let group = self.locale.text(item.group);
            let description = self.locale.text(item.description);
            let searchable = format!("{group} {key} {description}").to_lowercase();
            if !query
                .split_whitespace()
                .all(|part| searchable.contains(part))
            {
                continue;
            }
            if item.group != last_group {
                last_group = item.group;
                let indent = if width >= 4 { "  " } else { "" };
                for part in wrap_text_with_ansi(&group, width - indent.len()) {
                    lines.push((true, format!("{indent}{part}")));
                }
            }
            lines.extend(
                item_lines(&key, &description, width, key_width)
                    .into_iter()
                    .map(|line| (false, line)),
            );
        }
        if lines.is_empty() {
            lines.extend(
                wrap_text_with_ansi(&self.locale.text("native.help.empty"), width)
                    .into_iter()
                    .map(|line| (false, line)),
            );
        }
        lines
    }

    fn key_label(&self, item: &Item) -> String {
        if item.key.starts_with("native.help.key.") {
            self.locale.text(item.key)
        } else {
            item.key.to_owned()
        }
    }

    pub(crate) fn render(&self, theme: Theme, width: usize, height: usize) -> Vec<String> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let mut rows = Vec::new();
        let mut push =
            |text: &str, ink| rows.push(theme.paper(Panel, &fill(&theme.ink(ink, text), width)));
        push(
            &format!("  {}", self.locale.text("native.help.heading")),
            Strong,
        );
        if height > 1 {
            push(
                &format!(
                    "  {}",
                    self.locale.format(
                        "native.help.search",
                        &[("query", &self.query.text.replace('\n', " "))]
                    )
                ),
                Mint,
            );
        }
        self.width.set(width);
        let lines = self.lines();
        let capacity = height.saturating_sub(height.min(2));
        self.capacity.set(capacity);
        let offset = self
            .offset
            .get()
            .min(lines.len().saturating_sub(capacity.max(1)));
        self.offset.set(offset);
        for (heading, text) in lines.iter().skip(offset).take(capacity) {
            push(text, if *heading { Blue } else { Text });
        }
        rows
    }
}

// Keep one stable description column when there is room; on narrow screens,
// give the key and description separate wrapped rows instead of truncating them.
fn item_lines(key: &str, description: &str, width: usize, key_width: usize) -> Vec<String> {
    let indent = if width >= 8 { 4 } else { 0 };
    let padding = " ".repeat(indent);
    let key_cells = visible_width(key);
    if width >= indent + key_width + 2 + 12 {
        let column = indent + key_width + 2;
        let descriptions = wrap_text_with_ansi(description, width - column);
        let first = format!(
            "{padding}{}{}  {}",
            key,
            " ".repeat(key_width - key_cells),
            descriptions[0]
        );
        let mut lines = vec![first];
        lines.extend(
            descriptions
                .into_iter()
                .skip(1)
                .map(|line| format!("{}{line}", " ".repeat(column))),
        );
        lines
    } else {
        let mut lines: Vec<String> = wrap_text_with_ansi(key, width - indent)
            .into_iter()
            .map(|line| format!("{padding}{line}"))
            .collect();
        lines.extend(
            wrap_text_with_ansi(description, width - indent)
                .into_iter()
                .map(|line| format!("{padding}{line}")),
        );
        lines
    }
}

#[cfg(test)]
mod tests;
