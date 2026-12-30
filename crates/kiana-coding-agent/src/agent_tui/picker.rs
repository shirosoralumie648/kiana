//! Command and conversation menus own their current hit regions.
use super::*;
use crate::terminal_ui::style::*;
use kiana_tui::text::visible_width;

fn command_hint(query: &str) -> &'static str {
    if query.contains('\n') {
        "  Enter 执行命令   检测到换行，等待确认"
    } else {
        "  Enter 执行命令"
    }
}

impl Ui {
    fn empty_catalog(
        &self,
        w: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        wrap(
            "尚无可用模型。Ctrl+R 刷新目录，或在终端运行 kiana auth login --provider 渠道名。",
            w,
        )
        .into_iter()
        .take(cap)
        .enumerate()
        .map(|(offset, s)| {
            let hint = "Ctrl+R 刷新";
            if let Some((prefix, _)) = s.split_once(hint) {
                hits.row(
                    visible_width(prefix),
                    y + offset,
                    visible_width(hint),
                    Target::Key("\x12"),
                );
            }
            self.theme.ink(Peach, &s)
        })
        .collect()
    }

    fn model_title_hints(&self, title: &mut String, w: usize, hits: &mut Hits<Target>, y: usize) {
        for (hint, key) in [("Ctrl+R 刷新", "\x12"), ("Ctrl+O 详情", "\x0f")] {
            let x = visible_width(title) + 3;
            let width = visible_width(hint);
            if x + width <= w {
                hits.row(x, y, width, Target::Key(key));
                title.push_str("   ");
                title.push_str(hint);
            }
        }
    }

    fn session_columns(
        &self,
        items: &[Choice],
        w: usize,
        rows: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        let t = self.theme;
        let list_w = ((w * 42) / 100).clamp(24, w.saturating_sub(24));
        let preview_w = w.saturating_sub(list_w + 1);
        let selected = self.selected.min(items.len() - 1);
        let start = window(selected, items.len(), rows);
        let left = menu::choices(t, items, selected, list_w, rows);
        for r in 0..rows {
            let index = start + r;
            if index < items.len() {
                hits.row(0, y + r, list_w, Target::Choice(index));
            }
        }
        let preview = &items[selected].preview;
        (0..rows)
            .map(|r| {
                let left = left.get(r).cloned().unwrap_or_else(|| " ".repeat(list_w));
                let right = preview.get(r).map_or_else(
                    || t.paper(Sheet, &" ".repeat(preview_w)),
                    |line| {
                        let text = clip(line, preview_w);
                        t.paper(Sheet, &fill(&t.ink(Hint, &text), preview_w))
                    },
                );
                format!("{left}{}{right}", t.ink(Rule, "│"))
            })
            .collect()
    }

    fn action_hint(&self, kind: Picker, items: &[Choice]) -> Option<String> {
        let query = &self.query.text;
        if kind != Picker::Actions || !query.contains(char::is_whitespace) {
            return None;
        }
        if !self.work
            && !query.contains('\n')
            && let Some(id) = selection::pending_arguments(query.trim(), &self.picker_rows)
        {
            let key = format!("native.command.{}.args", id.replace(' ', "."));
            let args = self.locale.text(&key);
            let prompt = self.locale.text("native.command.missing_args");
            return Some(format!("  {prompt}  /{id} {args}"));
        }
        (self.work || items.is_empty() || query.contains('\n'))
            .then(|| command_hint(query).to_owned())
    }

    pub(super) fn picker_lines(
        &mut self,
        kind: Picker,
        w: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        if cap == 0 {
            if kind == Picker::Resources {
                self.hide_resource_details();
            }
            return vec![];
        }
        if kind == Picker::Panel(super::Panel::Authorize) {
            return self.authorization_lines(w, cap, hits, y);
        }
        if kind == Picker::Panel(super::Panel::Memory) {
            return self.memory_review_lines(w, cap, hits, y);
        }
        let t = self.theme;
        let items = self.choices();
        if self.sessions.loading() {
            return vec![t.ink(Hint, &self.locale.text("native.agent.sessions_loading"))];
        }
        if items.is_empty()
            && self.query.text.is_empty()
            && matches!(kind, Picker::Sessions | Picker::Fork)
        {
            let key = if kind == Picker::Fork {
                "native.agent.fork_empty"
            } else {
                "native.agent.sessions_empty"
            };
            return vec![t.ink(Hint, &self.locale.text(key))];
        }
        if items.is_empty() && kind == Picker::Models && self.query.text.is_empty() {
            return self.empty_catalog(w, cap, hits, y);
        }
        if items.is_empty()
            && self.query.text.is_empty()
            && matches!(kind, Picker::History | Picker::Skills)
        {
            return vec![t.ink(
                Hint,
                if kind == Picker::Skills {
                    "  当前会话没有已加载的技能  ·  Esc 返回"
                } else {
                    "  还没有输入历史  ·  Esc 返回"
                },
            )];
        }
        if kind == Picker::Files {
            return self.file_lines(&items, w, cap, hits, y);
        }
        if !self.work && matches!(kind, Picker::Models | Picker::Permissions) {
            return self.settings_lines(kind, &items, w, cap, hits, y);
        }
        let name = match kind {
            Picker::Panel(super::Panel::Settings) => "native.agent.settings",
            Picker::Panel(panel) => panel.title(),
            Picker::Actions => "native.key.commands",
            Picker::Models => "native.agent.model_title",
            Picker::Permissions => "权限",
            Picker::Effort => "推理强度",
            Picker::Skills => "当前会话技能",
            Picker::Resources => self.manager.title(),
            Picker::History => "输入历史",
            Picker::Files => "项目文件",
            Picker::Sessions => "native.agent.sessions_title",
            Picker::Fork => "从问题之前创建分支 · 文件保持原状",
        };
        let localized = name.starts_with("native.").then(|| self.locale.text(name));
        let name = localized.as_deref().unwrap_or(name);
        let mut title = format!(
            "  {name}   {} / {}",
            (self.selected + 1).min(items.len()),
            items.len()
        );
        let mut lines = vec![];
        if cap <= 1 && kind == Picker::Resources {
            self.hide_resource_details();
        }
        if cap > 1 && matches!(kind, Picker::Resources | Picker::Skills) {
            return self.resource_lines(&title, w, cap, hits, y);
        }
        if cap > 1 {
            if kind == Picker::Models {
                self.model_title_hints(&mut title, w, hits, y);
            }
            lines.push(t.ink(Hint, &title))
        }
        if let Some(hint) = self.action_hint(kind, &items) {
            hits.row(2, y + lines.len(), 14, Target::Key("\r"));
            lines.push(t.ink(Mint, &clip(&hint, w)));
        } else if kind == Picker::Sessions
            && w >= 64
            && cap.saturating_sub(lines.len()) >= 4
            && !items.is_empty()
        {
            lines.extend(self.session_columns(&items, w, cap - lines.len(), hits, y + lines.len()));
        } else {
            hits.choices(
                y + lines.len(),
                self.selected,
                items.len(),
                cap - lines.len(),
                Target::Choice,
            );
            lines.extend(menu::choices(
                t,
                &items,
                self.selected,
                w,
                cap - lines.len(),
            ))
        }
        lines
    }
}

/// Reserve the visible footer and give the active picker the remaining area.
pub(super) fn capacity(kind: Picker, rows: usize, used: usize) -> usize {
    let footer = if kind == Picker::Panel(super::Panel::Authorize) && rows < 7 {
        usize::from(rows >= 4)
    } else {
        2
    };
    let limit = match kind {
        Picker::Files
        | Picker::Resources
        | Picker::Skills
        | Picker::Panel(super::Panel::Memory | super::Panel::Authorize) => 30,
        _ => 9,
    };
    rows.saturating_sub(used + footer).min(limit)
}
