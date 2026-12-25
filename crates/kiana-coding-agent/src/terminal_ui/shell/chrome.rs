//! Place the unmodified child layout under the shared tabs. Translate
//! only the absolute cursor addresses emitted by Theme::frame, never pasted
//! or model-provided text. Pointer coordinates are mapped inversely.
use super::{Link, Tab};
use crate::terminal_ui::{
    locale::Locale,
    mouse::{Gesture, Pointer},
    style::{self, Hint, Mint, Peach, Theme},
};
use std::fmt::Write;

pub(crate) fn enabled((cols, rows): (usize, usize)) -> bool {
    cols >= 42 && rows >= 18
}

fn inset(frame: &str, top: &str) -> String {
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
    out
}

impl Link {
    pub(crate) fn agent_caption(&self, caption: String) {
        self.state.borrow_mut().status[self.tab as usize].caption = caption;
    }

    pub(in crate::terminal_ui) fn decorate(
        &self,
        frame: String,
        size: (usize, usize),
        locale: Locale,
    ) -> String {
        if !enabled(size) {
            return frame;
        }
        let (cols, _) = size;
        let width = cols.saturating_sub(1);
        let t = Theme::detect();
        let s = self.state.borrow();
        let current = &s.status[self.tab as usize];
        let peer = &s.status[self.tab.other() as usize];
        let label = |tab, name| {
            let color = if self.tab == tab {
                Mint
            } else if peer.needs > 0 {
                Peach
            } else {
                Hint
            };
            t.ink(color, name)
        };
        let tabs = format!(
            "  {}  │  {}",
            label(Tab::Agent, "Agent"),
            label(Tab::Work, "Work")
        );
        let switch = locale.text("native.shell.switch");
        let activity = if peer.needs > 0 {
            Some("native.shell.peer_needs")
        } else if peer.busy {
            Some("native.shell.peer_busy")
        } else {
            None
        };
        let right = activity.filter(|_| width > 74).map_or_else(
            || switch.clone(),
            |key| format!("{} · {switch}", locale.text(key)),
        );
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
        inset(&frame, &top)
    }
    pub(in crate::terminal_ui) fn pointer(
        &self,
        mut p: Pointer,
        size: (usize, usize),
        locale: Locale,
        click: bool,
    ) -> Option<Pointer> {
        if !enabled(size) {
            return Some(p);
        }
        if p.y == 0 {
            let target = match p.x {
                2..=6 => Some(Tab::Agent),
                12..=15 => Some(Tab::Work),
                x if (size.0.saturating_sub(
                    1 + kiana_tui::text::visible_width(&locale.text("native.shell.switch")),
                )..size.0 - 1)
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
        let result = inset(&body, "tabs");
        assert!(result.contains("\x1b[2;1H\x1b[2K问"));
        assert!(result.contains("\x1b[3;1H\x1b[2K答"));
        assert!(result.contains("\x1b[3;5H\x1b[?25h"));
        assert!(result.ends_with("\x1b[?2026l"));
    }
}
