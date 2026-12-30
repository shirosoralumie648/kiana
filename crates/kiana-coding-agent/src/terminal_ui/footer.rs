//! Fixed terminal spacing and one source for footer text and click cells.
use super::{
    locale::Locale,
    mouse::Hits,
    style::{Blue, Hint, Ink, Peach, Rule, Strong, Theme, fill, permission_badge, right_start},
};
use kiana_tui::text::visible_width;

const KEY_GAP: &str = "   ";
const STATUS_GAP: &str = " · ";

pub(crate) struct Shortcut<'a> {
    key: Option<&'a str>,
    label: String,
}

impl<'a> Shortcut<'a> {
    pub(crate) fn new(key: &'a str, label: String) -> Self {
        Self {
            key: Some(key),
            label,
        }
    }

    pub(crate) fn from_row(row: &'a str) -> Vec<Self> {
        row.split("  ")
            .map(str::trim)
            .filter_map(|group| {
                if group.is_empty() {
                    return None;
                }
                if let Some((key, label)) = group.split_once(' ') {
                    return Some(Self::new(key, label.into()));
                }
                if group.chars().all(|c| matches!(c, '↑' | '↓' | '←' | '→')) || group.is_ascii()
                {
                    return None;
                }
                Some(Self {
                    key: None,
                    label: group.into(),
                })
            })
            .collect()
    }

    pub(crate) fn is_escape(&self) -> bool {
        self.key == Some("Esc")
    }

    fn is_pointer(&self) -> bool {
        matches!(self.key, Some("Ctrl+\\" | "Shift+Drag" | "Shift+拖动"))
    }

    fn width(&self) -> usize {
        self.key.map_or(0, |key| visible_width(key) + 1) + visible_width(&self.label)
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
    let routed = session.routed_model();
    let effective_model = kiana_session::readonly_commands::selected_model(session)
        .and_then(|_| session.display_model())
        .map(|model| {
            session
                .model_runtime()
                .get_model(&model.provider, &model.id)
                .unwrap_or(model)
        });
    let mut status = Vec::new();
    if let Some(model) = effective_model {
        let requested = routed
            .as_ref()
            .and_then(|routed| routed.thinking_level)
            .unwrap_or_else(|| session.thinking_level());
        let effective = kiana_ai::models::clamp_thinking_level(&model, requested);
        let mut effort = locale.effort_for(Some(&model), effective);
        status.push(StatusItem::new(model.id, Strong, "model"));
        if effective != requested {
            effort.push_str(" · 这个型号没有按你选的强度发");
        }
        status.push(StatusItem::new(effort, Hint, "effort"));
    } else {
        status.push(StatusItem::new(
            format!("{} · /model", locale.text("shell.no_model")),
            Peach,
            "model",
        ));
    }
    let (symbol, ink) = permission_badge(session.permission_mode());
    status.push(StatusItem::new(
        format!("{symbol} {}", locale.permission(session.permission_mode())),
        ink,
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
    let width_of_core_hints = || {
        let mut width = 0;
        let mut count = 0usize;
        for hint in hints
            .iter()
            .filter(|hint| !hint.is_pointer())
            .take_while(|hint| !matches!(hint.key, Some("Ctrl+P" | "/")))
            .take(2)
        {
            width += hint.width();
            count += 1;
        }
        width + KEY_GAP.len() * count.saturating_sub(1)
    };
    let width_of_status = |items: &[StatusItem]| {
        items
            .iter()
            .map(|item| visible_width(&item.label))
            .sum::<usize>()
            + visible_width(STATUS_GAP) * items.len().saturating_sub(1)
    };
    while !status.is_empty() && width_of_status(&status) + width_of_hints(reserved) + 2 > width {
        if let Some(optional) = status
            .iter()
            .position(|item| matches!(item.action, "/context" | "effort"))
        {
            status.remove(optional);
            continue;
        }
        if width_of_status(&status) + width_of_core_hints() + 2 <= width {
            break;
        }
        if let Some(model) = status.iter().position(|item| item.action == "model") {
            status.remove(model);
            continue;
        }
        status.remove(status.len() - 1);
    }
    let space =
        width.saturating_sub(width_of_status(&status) + if status.is_empty() { 0 } else { 2 });
    let left = draw_shortcuts(theme, (space, row), hits, hints, 4, bind_hint);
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

pub(crate) fn draw_shortcuts<A: Clone + PartialEq>(
    theme: Theme,
    (space, row): (usize, usize),
    hits: &mut Hits<A>,
    hints: &[Shortcut<'_>],
    limit: usize,
    bind_hint: fn(&str) -> Option<A>,
) -> String {
    let mut x = 0;
    let mut labels: Vec<String> = Vec::new();
    let mut clickable = 0usize;
    for hint in hints {
        let n = hint.width();
        if hint.key.is_some() && clickable == limit {
            continue;
        }
        if x + n > space {
            continue;
        }
        if let Some(key) = hint.key {
            let group = format!("{key} {}", hint.label);
            hits.shortcuts(x, row, &group, bind_hint);
            labels.push(theme.key(key, &hint.label));
            clickable += 1;
        } else {
            labels.push(theme.ink(Hint, &hint.label));
        }
        x += n + KEY_GAP.len();
    }
    labels.join(KEY_GAP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_ui::mouse::{Gesture, Pointer};
    use crate::terminal_ui::style::Blue;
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
                StatusItem::new("+ 工作区内自动".into(), Blue, "permissions"),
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
        let mut narrow = Hits::new(37, 2);
        let row = draw(
            Theme::Plain,
            (37, 1),
            &mut narrow,
            &hints,
            statuses(),
            bind,
            Some,
        );
        assert!(row.contains("Enter 发送"));
        assert!(row.contains("Esc 取消"));
        assert!(row.ends_with("+ 工作区内自动"));
        assert!(!row.contains("Ctrl+T"));
        assert!(visible_width(&row) <= 37);
        let target = |hits: &Hits<&'static str>, x| {
            hits.target(Pointer {
                x,
                y: 1,
                gesture: Gesture::Click,
            })
            .map(|(target, _)| *target)
        };
        assert_eq!(target(&narrow, 1), Some("send"));
        assert_eq!(target(&narrow, 36), Some("permissions"));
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

    #[test]
    fn label_only_hints_are_visible_without_clicks_or_using_clickable_slots() {
        let hints = Shortcut::from_row("↑↓ 浏览   本轮结束后可切换   Esc 返回");
        assert_eq!(hints.len(), 3);
        assert_eq!(hints[1].key, None);
        assert_eq!(hints[1].label, "本轮结束后可切换");
        assert!(Shortcut::from_row("Enter  Esc").is_empty());
        assert!(Shortcut::from_row("↑↓  ←→  Tab  Enter").is_empty());
        assert!(Shortcut::from_row("↑↓  Tab  Enter  Esc").is_empty());

        let render = |width, hints: &[Shortcut<'_>], bind| {
            let mut hits = Hits::new(width, 1);
            let row = draw(
                Theme::Plain,
                (width, 0),
                &mut hits,
                hints,
                Vec::new(),
                bind,
                |_| None,
            );
            (row, hits)
        };
        let at = |hits: &Hits<&'static str>, x| {
            hits.target(Pointer {
                x,
                y: 0,
                gesture: Gesture::Click,
            })
            .map(|(target, _)| *target)
        };
        let (row, hits) = render(80, &hints, |key| (key == "Esc").then_some("escape"));
        assert!(row.contains("本轮结束后可切换"));
        let label_start = visible_width("↑↓ 浏览   ");
        let escape_start = visible_width("↑↓ 浏览   本轮结束后可切换   ");
        assert_eq!(at(&hits, label_start), None);
        assert_eq!(at(&hits, escape_start), Some("escape"));

        let clickable = Shortcut::from_row("A 一   B 二   C 三   D 四   本轮结束后可切换   E 五");
        let (row, hits) = render(200, &clickable, |_| Some("hit"));
        assert!(row.starts_with("A 一   B 二   C 三   D 四   本轮结束后可切换"));
        assert!(!row.contains("E 五"));
        assert_eq!(
            at(&hits, visible_width("A 一   B 二   C 三   D 四   ")),
            None
        );
        assert_eq!(at(&hits, 0), Some("hit"));
    }
}

#[cfg(test)]
#[path = "footer/priority_tests.rs"]
mod priority_tests;
