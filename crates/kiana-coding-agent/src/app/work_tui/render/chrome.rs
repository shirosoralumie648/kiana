//! Work retains the section and team controls inside the shared shell.
use super::*;
impl Ui {
    pub(super) fn footer_status(&self) -> Vec<StatusItem> {
        let mut status = footer::session_status(self.locale, &self.session);
        let pending = progress::progress_counts(&self.progress_items()).needs;
        // 进行中页的“需要你”计数已经放在页面标题里，底部不再重复一份。
        if self.page == Page::Home || (pending > 0 && self.page != Page::Progress) {
            status.push(StatusItem::new(
                self.locale
                    .format("native.needs", &[("count", &pending.to_string())]),
                if pending > 0 { Peach } else { Hint },
                "next",
            ));
        }
        status
    }

    pub(super) fn masthead(&self, w: usize, hits: &mut Hits<Target>) -> String {
        let t = self.theme;
        if self.conversation_home() {
            return self.conversation_heading(w, hits);
        }
        let mut left = t.brand("Work");
        let brand = visible_width(&left);
        hits.row(0, 0, brand, pointer::tab(0));
        let fallback = self.locale.text("native.work.desk");
        let group = self
            .team()
            .map(|team| team.name.as_str())
            .unwrap_or(&fallback);
        if w >= 38 {
            left.push_str(&format!(
                "  {}  {}",
                t.ink(Rule, "/"),
                t.ink(Text, &clip(group, w / 4))
            ));
        }
        hits.row(
            brand + 5,
            0,
            visible_width(&left).saturating_sub(brand + 5),
            pointer::tab(6),
        );
        let mut right = Vec::new();
        let mut actions = vec![];
        if self.browser.is_some() {
            actions.push(Target::Command("web"));
            right.push(t.ink(Peach, "网页已开启"))
        }
        if self.client.busy() {
            actions.push(pointer::tab(0));
            right.push(t.ink(Mint, &self.locale.text("native.work.replying")));
        }
        let status = right.join("   ");
        if let Some(mut x) = right_start(&left, &status, w) {
            for (label, action) in right.iter().zip(actions) {
                let n = visible_width(label);
                hits.row(x, 0, n, action);
                x += n + 3;
            }
        }
        pair(&left, &status, w)
    }
    pub(super) fn tabs(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        let t = self.theme;
        let active = self.section();
        let mut tabs = Vec::new();
        let mut x = 0;
        let gap = if w >= 53 { 2 } else { 1 };
        for (index, (i, name)) in [
            (0, "native.work.home"),
            (1, "native.work.progress"),
            (6, "native.work.teams"),
        ]
        .into_iter()
        .enumerate()
        {
            let name = self.locale.text(name);
            let label = if w >= 53 {
                format!("Alt+{} {name}", index + 1)
            } else {
                name
            };
            let label = if t == Theme::Plain {
                format!("{}{label} ", if index == active { "›" } else { " " })
            } else if index == active {
                t.chip(&label)
            } else {
                t.ink(Hint, &format!(" {label} "))
            };
            let width = visible_width(&label);
            if x + width > w {
                break;
            }
            hits.row(x, y, width, pointer::tab(i));
            x += width + gap;
            tabs.push(label);
        }
        let nav = tabs.join(&" ".repeat(gap));
        x = visible_width(&nav) + 2;
        let mut right = Vec::new();
        let projects = self.locale.text("native.work.projects");
        let files = self.locale.text("native.work.artifacts");
        let commands = format!("Ctrl+P {}", self.locale.text("native.key.commands"));
        let sections = format!("Ctrl+X {}", self.locale.text("native.work.sections"));
        let shortcuts = if w < 66 {
            [
                (projects.as_str(), pointer::tab(5)),
                (files.as_str(), pointer::tab(2)),
                (commands.as_str(), Target::Key("\x10")),
            ]
        } else {
            [
                (sections.as_str(), Target::Key("\x18")),
                (projects.as_str(), pointer::tab(5)),
                (commands.as_str(), Target::Key("\x10")),
            ]
        };
        for (name, action) in shortcuts {
            let width = visible_width(name);
            if x + width <= w {
                right.push((name, action));
                x += width + 2;
            }
        }
        let commands = right
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join("  ");
        if let Some(mut x) = right_start(&nav, &commands, w) {
            for (name, action) in right {
                let n = visible_width(name);
                hits.row(x, y, n, action);
                x += n + 2;
            }
        }
        pair(&nav, &t.ink(Hint, &commands), w)
    }
}
