//! Fixed terminal spacing and one source for footer text and click cells.
use super::{
    locale::Locale,
    mouse::Hits,
    style::{Hint, Ink, Mint, Peach, Rule, Strong, Theme, fill, right_start},
};
use kiana_tui::text::visible_width;

const KEY_GAP: &str = "   ";
const STATUS_GAP: &str = " · ";

pub(crate) struct Shortcut<'a> {
    key: &'a str,
    label: String,
}

impl<'a> Shortcut<'a> {
    pub(crate) fn new(key: &'a str, label: String) -> Self {
        Self { key, label }
    }

    pub(crate) fn from_row(row: &'a str) -> Vec<Self> {
        row.split("  ")
            .map(str::trim)
            .filter_map(|group| {
                group
                    .split_once(' ')
                    .map(|(key, label)| Self::new(key, label.into()))
            })
            .collect()
    }

    pub(crate) fn is_escape(&self) -> bool {
        self.key == "Esc"
    }

    fn width(&self) -> usize {
        visible_width(self.key) + 1 + visible_width(&self.label)
    }
}

pub(crate) struct StatusItem {
    label: String,
    color: Ink,
    action: &'static str,
}

impl StatusItem {
    pub(crate) fn new(label: String, color: Ink, action: &'static str) -> Self {
        Self {
            label: super::clean(&label.replace(['\n', '\r', '\t'], " ")),
            color,
            action,
        }
    }
}

pub(crate) fn session_status(
    locale: Locale,
    session: &kiana_session::AgentSession,
) -> Vec<StatusItem> {
    let model = kiana_session::readonly_commands::selected_model_id(session);
    let mut status = Vec::new();
    if let Some(model) = model {
        status.push(StatusItem::new(model, Strong, "model"));
        status.push(StatusItem::new(
            locale.effort(session.thinking_level()),
            Hint,
            "effort",
        ));
    } else {
        status.push(StatusItem::new(
            format!("{} · /model", locale.text("shell.no_model")),
            Peach,
            "model",
        ));
    }
    status.push(StatusItem::new(
        locale.permission(session.permission_mode()),
        Mint,
        "permissions",
    ));
    status
}

pub(crate) fn draw<A: Clone + PartialEq>(
    theme: Theme,
    (width, row): (usize, usize),
    hits: &mut Hits<A>,
    hints: &[Shortcut<'_>],
    mut status: Vec<StatusItem>,
    bind_hint: fn(&str) -> Option<A>,
    bind_status: impl Fn(&'static str) -> Option<A>,
) -> String {
    let reserved = match width {
        86.. => 4,
        76.. => 3,
        _ => 2,
    };
    let width_of_hints = |count| {
        hints.iter().take(count).map(Shortcut::width).sum::<usize>()
            + KEY_GAP.len() * hints.len().min(count).saturating_sub(1)
    };
    let width_of_status = |items: &[StatusItem]| {
        items
            .iter()
            .map(|item| visible_width(&item.label))
            .sum::<usize>()
            + visible_width(STATUS_GAP) * items.len().saturating_sub(1)
    };
    while !status.is_empty() && width_of_status(&status) + width_of_hints(reserved) + 2 > width {
        let optional = status
            .iter()
            .position(|item| matches!(item.action, "/context" | "effort"))
            .or_else(|| status.iter().position(|item| item.action == "model"));
        if let Some(optional) = optional {
            status.remove(optional);
        } else if width_of_status(&status) + width_of_hints(2) + 2 <= width {
            break;
        } else {
            status.remove(status.len() - 1);
        }
    }
    let space =
        width.saturating_sub(width_of_status(&status) + if status.is_empty() { 0 } else { 2 });
    let mut x = 0;
    let mut labels = Vec::new();
    for hint in hints {
        let n = hint.width();
        if labels.len() == 4 {
            break;
        }
        if x + n > space {
            continue;
        }
        let group = format!("{} {}", hint.key, hint.label);
        hits.shortcuts(x, row, &group, bind_hint);
        labels.push(theme.key(hint.key, &hint.label));
        x += n + KEY_GAP.len();
    }
    let left = labels.join(KEY_GAP);
    let right = status
        .iter()
        .map(|item| theme.ink(item.color, &item.label))
        .collect::<Vec<_>>()
        .join(&theme.ink(Rule, STATUS_GAP));
    let Some(mut x) = right_start(&left, &right, width).filter(|_| !status.is_empty()) else {
        return left;
    };
    let text = format!("{}{right}", fill(&left, x));
    for item in status {
        let n = visible_width(&item.label);
        if let Some(action) = bind_status(item.action) {
            hits.row(x, row, n, action);
        }
        x += n + visible_width(STATUS_GAP);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_ui::mouse::{Gesture, Pointer};

    #[test]
    fn footer_keeps_only_whole_visible_shortcuts_and_reserves_permission() {
        let hints = [
            Shortcut::new("Enter", "发送".into()),
            Shortcut::new("Esc", "取消".into()),
            Shortcut::new("Ctrl+T", "文件".into()),
            Shortcut::new("Tab", "排队".into()),
            Shortcut::new("Ctrl+S", "暂存".into()),
        ];
        let statuses = || {
            vec![
                StatusItem::new("fixture-model-with-a-long-label".into(), Strong, "model"),
                StatusItem::new("关闭思考".into(), Hint, "effort"),
                StatusItem::new("工作区权限".into(), Mint, "permissions"),
            ]
        };
        let bind: fn(&str) -> Option<&'static str> = |key| match key {
            "Enter" => Some("send"),
            "Esc" => Some("cancel"),
            "Ctrl+T" => Some("files"),
            "Tab" => Some("queue"),
            "Ctrl+S" => Some("stash"),
            _ => None,
        };
        let mut narrow = Hits::new(34, 2);
        let row = draw(
            Theme::Plain,
            (34, 1),
            &mut narrow,
            &hints,
            statuses(),
            bind,
            Some,
        );
        assert!(row.contains("Enter 发送"));
        assert!(row.contains("Esc 取消"));
        assert!(row.ends_with("工作区权限"));
        assert!(!row.contains("Ctrl+T"));
        assert!(visible_width(&row) <= 34);
        let target = |hits: &Hits<&'static str>, x| {
            hits.target(Pointer {
                x,
                y: 1,
                gesture: Gesture::Click,
            })
            .map(|(target, _)| *target)
        };
        assert_eq!(target(&narrow, 1), Some("send"));
        assert_eq!(target(&narrow, 33), Some("permissions"));
        let mut wide = Hits::new(200, 2);
        let row = draw(
            Theme::Plain,
            (200, 1),
            &mut wide,
            &hints,
            statuses(),
            bind,
            Some,
        );
        assert!(row.contains("Tab 排队"));
        assert!(!row.contains("Ctrl+S"));
    }

    #[test]
    fn dynamic_status_is_normalized_before_layout_and_target_registration() {
        let label = StatusItem::new("fixture\n北\tmodel\u{202e}\x1b".into(), Strong, "model");
        assert_eq!(label.label, "fixture 北 model");
        let mut hits = Hits::new(30, 1);
        let row = draw(
            Theme::Plain,
            (30, 0),
            &mut hits,
            &[],
            vec![label],
            |_| None,
            Some,
        );
        let start = 30 - visible_width("fixture 北 model");
        assert_eq!(row.trim_start(), "fixture 北 model");
        let at = |x| {
            hits.target(Pointer {
                x,
                y: 0,
                gesture: Gesture::Click,
            })
            .map(|(id, _)| *id)
        };
        assert_eq!(at(start - 1), None);
        assert_eq!(at(start), Some("model"));
        assert_eq!(at(29), Some("model"));
    }
}
