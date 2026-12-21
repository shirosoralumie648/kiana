//! Work retains the section and team controls inside the shared shell.
use super::*;
impl Ui {
    pub(super) fn masthead(&self, w: usize, hits: &mut Hits<Target>, shared: bool) -> String {
        let t = self.theme;
        let mut left = t.brand("Work");
        let brand = visible_width(&left);
        hits.row(0, 0, brand, pointer::tab(0));
        let group = self
            .team()
            .map(|team| team.name.as_str())
            .unwrap_or("个人工作台");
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
        if self.page == Page::Home || self.page == Page::Progress {
            let p = &self.progress;
            let action = p.action + self.approvals.cards.len();
            let summary = if w < 65 {
                format!("需要你 {} · 在做 {}", action, p.working)
            } else {
                format!(
                    "需要你 {} · 在做 {} · 今天交付 {}",
                    action, p.working, p.today
                )
            };
            right.push(t.ink(if action > 0 { Peach } else { Hint }, &summary));
            actions.push(pointer::tab(1));
        } else if self.progress.action + self.approvals.cards.len() > 0 {
            actions.push(Target::Command("next"));
            right.push(t.ink(
                Peach,
                &format!(
                    "{} 需处理",
                    self.progress.action + self.approvals.cards.len()
                ),
            ))
        }
        if self.client.busy() {
            actions.push(pointer::tab(0));
            right.push(t.ink(Mint, "管家正在回复…"))
        }
        let model = self.model().unwrap_or_else(|| "/model 选择模型".into());
        if !shared
            && w > 46
            && visible_width(&left) + visible_width(&right.join("   ")) + w / 4 + 6 <= w
        {
            actions.push(Target::Command("model"));
            right.push(t.ink(Hint, &clip(&model, w / 4)))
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
        for (index, (i, name)) in [(0, "管家"), (1, "进行中"), (6, "团队")]
            .into_iter()
            .enumerate()
        {
            let label = if w >= 42 {
                format!("Alt+{} {name}", index + 1)
            } else {
                name.to_owned()
            };
            let label = if index == active {
                t.chip(&label)
            } else {
                t.ink(Hint, &label)
            };
            let width = visible_width(&label);
            hits.row(x, y, width, pointer::tab(i));
            x += width + gap;
            tabs.push(label);
        }
        let nav = tabs.join(&" ".repeat(gap));
        x = visible_width(&nav) + 2;
        let mut right = Vec::new();
        let shortcuts = if w < 66 {
            [
                ("项目", pointer::tab(5)),
                ("产物", pointer::tab(2)),
                ("Ctrl+P 命令", Target::Key("\x10")),
            ]
        } else {
            [
                ("Ctrl+X 切换", Target::Key("\x18")),
                ("项目", pointer::tab(5)),
                ("Ctrl+P 命令", Target::Key("\x10")),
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
