mod session_data;
pub(crate) mod sessions;

pub use sessions::{
    RenameSessionFn, RequestRenderFn, SessionLoaderFuture, SessionSelectorComponent,
    SessionSelectorOptions, SessionsLoader, StringCallback, VoidCallback,
};

use std::ops::Range;

use kiana_tui::components::input::{Input, InputOptions};
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::text::truncate_to_width;
use kiana_tui::theme::ThemeColor;
use kiana_tui::tui::{Component, Focusable};
use kiana_tui::ui_kit::keybinding_hints::key_text;

use super::{fit_line, paint_fg};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Locale {
    #[default]
    En,
    ZhCn,
}

struct List {
    input: Input,
    entries: Vec<usize>,
    selected: usize,
    page: usize,
}

impl List {
    fn new(rows: usize, locale: Locale) -> Self {
        Self {
            input: Input::new(InputOptions {
                prompt: Some("/ ".into()),
                placeholder: Some(tr(locale, "Search", "搜索").into()),
                ..Default::default()
            }),
            entries: Vec::new(),
            selected: 0,
            page: rows.saturating_sub(7).clamp(1, 12),
        }
    }

    fn replace(&mut self, entries: Vec<usize>, selection: Option<usize>) {
        self.selected = selection
            .and_then(|index| entries.iter().position(|entry| *entry == index))
            .unwrap_or(0);
        self.entries = entries;
    }

    fn current(&self) -> Option<usize> {
        self.entries.get(self.selected).copied()
    }

    fn move_selection(&mut self, direction: isize, wrap: bool) {
        let length = self.entries.len();
        if length == 0 {
            return;
        }
        let next = self.selected as isize + direction;
        self.selected = if wrap {
            next.rem_euclid(length as isize) as usize
        } else {
            next.clamp(0, length as isize - 1) as usize
        };
    }

    fn visible(&self, page: usize) -> Range<usize> {
        let start = self
            .selected
            .saturating_sub(page / 2)
            .min(self.entries.len().saturating_sub(page));
        start..(start + page).min(self.entries.len())
    }

    fn search(&mut self, data: &str) -> bool {
        let previous = self.input.get_value().to_owned();
        self.input.handle_input(data);
        self.input.get_value() != previous
    }

    fn render(
        &mut self,
        width: usize,
        heading: &str,
        page: usize,
        mut label: impl FnMut(usize) -> String,
    ) -> Vec<String> {
        let mut lines = vec![title(heading, width)];
        lines.extend(self.input.render(width));
        for position in self.visible(page) {
            let selected = self.selected == position;
            let marker = if selected { '›' } else { ' ' };
            let line = fit_line(
                &format!("{marker} {}", label(self.entries[position])),
                width,
            );
            lines.push(if selected {
                paint_fg(ThemeColor::DecisionAccent, &line)
            } else {
                line
            });
        }
        lines
    }
}

fn binding(data: &str, id: &str) -> bool {
    get_keybindings().matches(data, id)
}

fn list_motion(data: &str, page: usize) -> Option<(isize, bool)> {
    [
        ("tui.select.up", -1, true),
        ("tui.select.down", 1, true),
        ("tui.select.pageUp", -(page as isize), false),
        ("tui.select.pageDown", page as isize, false),
    ]
    .into_iter()
    .find_map(|(key, offset, wrap)| binding(data, key).then_some((offset, wrap)))
}

fn submit(data: &str) -> bool {
    binding(data, "tui.select.confirm") || binding(data, "tui.input.submit") || data == "\n"
}

fn tr(locale: Locale, en: &'static str, zh: &'static str) -> &'static str {
    if locale == Locale::ZhCn { zh } else { en }
}

fn title(text: &str, width: usize) -> String {
    paint_fg(ThemeColor::DecisionAccent, &fit_line(text, width))
}

fn hints(items: &[(&'static str, &str)], width: usize) -> Vec<String> {
    hints_with(items, width, key_text)
}

fn hints_with(
    items: &[(&'static str, &str)],
    width: usize,
    label_for: impl Fn(&'static str) -> String,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for (keys, label) in items {
        let keys = keys
            .split('/')
            .map(&label_for)
            .filter(|key| !key.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        if keys.is_empty() {
            continue;
        }
        let item = format!("{keys} {label}");
        let extended = if line.is_empty() {
            item.clone()
        } else {
            format!("{line} · {item}")
        };
        if kiana_tui::text::visible_width(&extended) > width && !line.is_empty() {
            lines.push(paint_fg(ThemeColor::Muted, &fit_line(&line, width)));
            line = item;
        } else {
            line = extended;
        }
    }
    lines.push(paint_fg(ThemeColor::Muted, &fit_line(&line, width)));
    lines
}

fn edit_input(value: &str, focused: bool) -> Input {
    let mut input = Input::new(Default::default());
    input.set_value(value);
    input.set_focused(focused);
    input
}

fn edit_lines(input: &mut Input, heading: &str, width: usize, locale: Locale) -> Vec<String> {
    let mut lines = vec![title(heading, width)];
    lines.extend(input.render(width));
    lines.push(truncate_to_width(
        tr(
            locale,
            "↑/↓ Select · Enter Run · Esc Back",
            "↑/↓ 选择 · 回车执行 · Esc 返回",
        ),
        width,
        "…",
        false,
    ));
    lines
}
