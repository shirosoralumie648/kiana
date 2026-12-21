//! Place the unmodified child layout between two common rows. Translate
//! only the absolute cursor addresses emitted by Theme::frame, never pasted
//! or model-provided text. Pointer coordinates are mapped inversely.
use super::{Link, Tab};
use crate::terminal_ui::{
    model_catalog,
    mouse::{Gesture, Pointer},
    style::{self, Hint, Mint, Strong, Theme},
};
use std::fmt::Write;

pub(crate) fn enabled((cols, rows): (usize, usize)) -> bool {
    cols >= 42 && rows >= 18
}

fn inset(frame: &str, top: &str, bottom: &str, rows: usize) -> String {
    const START: &str = "\x1b[?2026h\x1b[?25l\x1b[H";
    let Some(body) = frame.strip_prefix(START) else {
        return frame.to_owned();
    };
    let mut out = format!("{START}\x1b[1;1H\x1b[2K{top}");
    for part in body.split_inclusive('\x1b') {
        if let Some(command) = part.strip_prefix('[')
            && let Some((row, rest)) = command.split_once(';')
            && let Ok(row) = row.parse::<usize>()
            && let Some((col, _)) = rest.split_once('H')
            && col.parse::<usize>().is_ok()
        {
            let _ = write!(out, "[{};{}", row.saturating_add(1), rest);
            continue;
        }
        out.push_str(part);
    }
    let end = out.rfind("\x1b[?2026l").unwrap_or(out.len());
    let before_cursor = out[..end]
        .strip_suffix("\x1b[?25h")
        .and_then(|s| s.rfind("\x1b["))
        .unwrap_or(end);
    out.insert_str(before_cursor, &format!("\x1b[{rows};1H\x1b[2K{bottom}"));
    out
}

/// Derive drawing and hit locations from the same cell widths. Neither a
/// truncated model label nor Unicode text may move a permission target.
struct Footer {
    text: String,
    actions: Vec<(std::ops::Range<usize>, &'static str)>,
}

impl Footer {
    fn build(theme: Theme, width: usize, status: &super::Status, peer: &super::Status) -> Self {
        use kiana_tui::text::visible_width;
        let mut actions = Vec::new();
        let count = status.needs + peer.needs;
        let mut right = format!("{} · 需要你 {count} ", status.permission);
        if !status.usage.is_empty()
            && visible_width(&right) + visible_width(&status.usage) + 25 <= width
        {
            right = format!("{} · {right}", status.usage);
        }
        let space = width.saturating_sub(visible_width(&right) + 4);
        let mut left = "  ".to_owned();
        if !status.mode.is_empty() && space > 24 {
            left.push_str(&status.mode);
            left.push_str(" · ");
        }
        if let Some(m) = &status.selected {
            let effort = format!("{:?}", m.level).to_ascii_lowercase();
            for (item, command) in [
                (&*m.id, "/model"),
                (model_catalog::effort_label(&effort), "/effort"),
                (&*m.provider, "/runtime"),
            ] {
                let gap = if actions.is_empty() { "" } else { " · " };
                let x = visible_width(&left) + visible_width(gap);
                if x >= space + 2 {
                    break;
                }
                let text = style::clip(item, space + 2 - x);
                actions.push((x..x + visible_width(&text), command));
                left.push_str(gap);
                left.push_str(&text);
            }
        } else {
            left.push_str(&style::clip("未选模型 · /model", space));
            actions.push((2..visible_width(&left), "/model"));
        }
        if let Some(x) = style::right_start(&left, &right, width) {
            let offset = if !status.usage.is_empty() && right.starts_with(&status.usage) {
                let len = visible_width(&status.usage);
                actions.push((x..x + len, "/context"));
                len + 3
            } else {
                0
            };
            actions.push((
                x + offset..x + offset + visible_width(&status.permission),
                "/permissions",
            ));
        }
        let text = style::pair(
            &theme.ink(Strong, &left),
            &theme.ink(if count > 0 { Mint } else { Hint }, &right),
            width,
        );
        Self { text, actions }
    }
}

const SWITCH: &str = "Ctrl+Tab / F12 切换 ";

impl Link {
    /// Merge short-window Agent status into the shell's existing rows.
    pub(crate) fn agent_summary(&self, caption: String, usage: String, mode: String) {
        let mut state = self.state.borrow_mut();
        let status = &mut state.status[self.tab as usize];
        status.caption = caption;
        status.usage = usage;
        status.mode = mode;
    }

    pub(in crate::terminal_ui) fn decorate(&self, frame: String, size: (usize, usize)) -> String {
        if !enabled(size) {
            return frame;
        }
        let (cols, rows) = size;
        let width = cols.saturating_sub(1);
        let t = Theme::detect();
        let s = self.state.borrow();
        let current = &s.status[self.tab as usize];
        let peer = &s.status[self.tab.other() as usize];
        let label = |tab, name| t.ink(if self.tab == tab { Mint } else { Hint }, name);
        let tabs = format!(
            "  {}  │  {}",
            label(Tab::Agent, "Agent"),
            label(Tab::Work, "Work")
        );
        let activity = if peer.needs > 0 {
            "另一个标签待处理 · "
        } else if peer.busy {
            "另一个标签运行中 · "
        } else {
            ""
        };
        let right = if width > 74 {
            format!("{activity}{SWITCH}")
        } else {
            SWITCH.to_owned()
        };
        let space = width.saturating_sub(
            kiana_tui::text::visible_width(&tabs) + kiana_tui::text::visible_width(&right) + 5,
        );
        let tabs = if !current.caption.is_empty() && space > 8 {
            format!(
                "{tabs}   {}",
                t.ink(Hint, &style::clip(&current.caption, space))
            )
        } else {
            tabs
        };
        let top = style::pair(&tabs, &t.ink(Hint, &right), width);
        let bottom = Footer::build(t, width, current, peer);
        inset(&frame, &top, &bottom.text, rows)
    }
    pub(in crate::terminal_ui) fn pointer(
        &self,
        mut p: Pointer,
        size: (usize, usize),
        click: bool,
    ) -> Option<Pointer> {
        if !enabled(size) {
            return Some(p);
        }
        if p.y == 0 {
            let target = match p.x {
                2..=6 => Some(Tab::Agent),
                12..=15 => Some(Tab::Work),
                x if (size.0 - 1 - kiana_tui::text::visible_width(SWITCH)..size.0 - 2)
                    .contains(&x) =>
                {
                    Some(self.tab.other())
                }
                _ => None,
            };
            if click && p.gesture == Gesture::Click && target == Some(self.tab.other()) {
                self.switch("");
            }
            return None;
        }
        if p.y >= size.1.saturating_sub(1) {
            if click && p.gesture == Gesture::Click && p.y == size.1 - 1 {
                let mut state = self.state.borrow_mut();
                let footer = Footer::build(
                    Theme::Plain,
                    size.0 - 1,
                    &state.status[self.tab as usize],
                    &state.status[self.tab.other() as usize],
                );
                if state.pending.is_none()
                    && let Some((_, cmd)) = footer
                        .actions
                        .iter()
                        .find(|(range, _)| range.contains(&p.x))
                {
                    state.pending = Some((*cmd).to_owned());
                }
            }
            return None;
        }
        p.y -= 1;
        Some(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_addresses_move_and_cursor_is_restored() {
        let body = Theme::Plain.frame(&["问".into(), "答".into()], 80, 2, Some((4, 1)));
        let result = inset(&body, "tabs", "status", 4);
        assert!(result.contains("\x1b[2;1H\x1b[2K问"));
        assert!(result.contains("\x1b[3;1H\x1b[2K答"));
        assert!(result.contains("\x1b[3;5H\x1b[?25h"));
        assert!(result.contains("\x1b[4;1H\x1b[2Kstatus"));
        assert!(result.ends_with("\x1b[?2026l"));
    }
}
