//! Optional compact home. Task rows use the existing progress projection.
use super::*;

impl Ui {
    pub(in crate::app::work_tui) fn conversation_home(&self) -> bool {
        self.page == Page::Home
            && self.form.is_none()
            && self
                .session
                .settings_manager()
                .resolved()
                .value()
                .pointer("/work/conversationHome")
                .and_then(Value::as_bool)
                == Some(true)
    }

    pub(super) fn conversation_heading(&self, w: usize, hits: &mut Hits<Target>) -> String {
        let counts = progress::progress_counts(&self.progress_items());
        let english = self.locale == crate::terminal_ui::locale::Locale::English;
        let status = if counts.working + counts.needs == 0 {
            String::new()
        } else if english {
            format!("{} working · {} need you", counts.working, counts.needs)
        } else {
            format!("{} 件在做 · {} 件等你", counts.working, counts.needs)
        };
        let mut title = self
            .theme
            .ink(Strong, if english { "Assistant" } else { "管家" });
        if self.browser.is_some() {
            let warning = if english {
                "Web active"
            } else {
                "网页已开启"
            };
            title.push_str("  ");
            hits.row(
                visible_width(&title),
                0,
                visible_width(warning),
                Target::Command("web"),
            );
            title.push_str(&self.theme.ink(Peach, warning));
        }
        let color = if counts.needs > 0 { Peach } else { Hint };
        if let Some(x) = right_start(&title, &status, w).filter(|_| !status.is_empty()) {
            hits.row(x, 0, visible_width(&status), Target::Command("progress"));
        }
        pair(&title, &self.theme.ink(color, &status), w)
    }

    pub(in crate::app::work_tui) fn home_progress(&self, narrow: bool) -> Vec<Item> {
        self.progress_items()
            .into_iter()
            .filter(|item| {
                !progress::is_delivered(item)
                    && (!narrow
                        || item.progress.is_some_and(|state| {
                            state.needs_attention() || state == progress::ListStatus::Working
                        }))
            })
            .take(5)
            .collect()
    }

    pub(super) fn conversation_shortcuts(&self) -> Vec<Shortcut<'static>> {
        [
            ("Enter", "native.key.send"),
            ("Alt+2", "native.work.progress"),
            ("/", "native.key.commands"),
            ("?", "native.key.help"),
        ]
        .into_iter()
        .map(|(key, label)| Shortcut::new(key, self.locale.text(label)))
        .collect()
    }

    pub(super) fn conversation_layout(
        &mut self,
        w: usize,
        h: usize,
        hits: &mut Hits<Target>,
    ) -> Vec<String> {
        let narrow = w < 80;
        let mut visible = if h >= 8 {
            self.home_progress(narrow)
        } else {
            vec![]
        };
        visible.truncate(h.saturating_sub(7));
        let reserved = if visible.is_empty() {
            0
        } else {
            visible.len() + 1
        };
        let cap = h.saturating_sub(reserved);
        let empty = self.history.is_empty() && self.waiting.is_empty() && self.reports().is_empty();
        let mut lines = if empty {
            self.measure_scroll(0, cap);
            self.conversation_greeting(w, cap, hits, !visible.is_empty())
        } else {
            hits.wheel(0, 0, w, cap, Target::Scroll);
            self.transcript_rows(w, cap, hits, 0)
        };
        lines.resize(cap, String::new());
        if !visible.is_empty() {
            let heading = if self.locale == crate::terminal_ui::locale::Locale::English {
                "Tasks · View all"
            } else {
                "任务 · 查看全部"
            };
            hits.row(0, lines.len(), w, Target::Command("progress"));
            lines.push(self.theme.ink(Hint, &clip(heading, w)));
            for (slot, item) in visible.into_iter().enumerate() {
                if item.key != "pending-card" {
                    hits.row(
                        0,
                        lines.len(),
                        w,
                        Target::HomeProgress {
                            key: item.key.clone(),
                            slot,
                            narrow,
                        },
                    );
                }
                let tag = home_tag(&item, self.locale);
                let needs = item
                    .progress
                    .is_some_and(progress::ListStatus::needs_attention);
                let title = clip(&item.title, w.saturating_sub(visible_width(tag) + 6) / 2);
                let text = format!("{tag} · {title} · {}", item.detail);
                lines.push(
                    self.theme
                        .ink(if needs { Peach } else { Text }, &clip(&text, w)),
                );
            }
        }
        lines.resize(h, String::new());
        lines
    }

    fn conversation_greeting(
        &self,
        w: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        active: bool,
    ) -> Vec<String> {
        if cap == 0 {
            return Vec::new();
        }
        let greeting = if active {
            "native.work.greeting_followup"
        } else {
            "native.work.greeting"
        };
        let mut lines = vec![
            self.theme
                .ink(Strong, &clip(&self.locale.text(greeting), w)),
        ];
        if self.model().is_none() && cap > 1 {
            let warning = wrap(&self.locale.text("native.work.no_model"), w);
            let count = warning.len().min(cap - 1);
            hits.area(0, lines.len(), w, count, Target::Command("model"));
            lines.extend(
                warning
                    .into_iter()
                    .take(count)
                    .map(|line| self.theme.ink(Peach, &line)),
            );
        }
        lines
    }
}
fn home_tag(item: &Item, locale: crate::terminal_ui::locale::Locale) -> &str {
    use progress::ListStatus::*;
    if locale != crate::terminal_ui::locale::Locale::English {
        return item.tag.strip_suffix(" · 需要你").unwrap_or(&item.tag);
    }
    match item.progress {
        Some(Waiting) => "! Waiting",
        Some(Review) => "? Review",
        Some(Working) => "> Working",
        Some(Blocked) => "~ Queued or blocked",
        Some(Paused) => "~ Paused",
        Some(Failed) => "x Failed",
        Some(Done) => "+ Done",
        _ => "- Unknown",
    }
}
