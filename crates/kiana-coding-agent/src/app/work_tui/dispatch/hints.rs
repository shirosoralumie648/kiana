use super::*;
use crate::terminal_ui::{
    footer::{self, Shortcut},
    locale::Locale,
};

type Hint = (&'static str, &'static str);

pub(super) fn can_edit_items(view: &Value) -> bool {
    let card = &view["card"];
    view["private"] != true
        && card["checkItems"].is_array()
        && !card["ticket"].is_string()
        && !card["parent"].is_string()
        && !card["parallel"].is_array()
}

impl Ui {
    pub(in crate::app::work_tui) fn card_hints(&self) -> Vec<Hint> {
        if !self.card_painted {
            return vec![("Esc", "native.dispatch.discard")];
        }
        match &self.card {
            Some(review) => actions(&review.view()),
            None => vec![("Esc", "native.key.back")],
        }
    }
}

// Keep confirmation, cancellation and help ahead of optional actions when space is tight.
fn actions(view: &Value) -> Vec<Hint> {
    let card = &view["card"];
    let discard = ("Esc", "native.dispatch.discard");
    if view["private"] == true {
        let confirm = if card["device"].is_string() {
            "native.dispatch.send"
        } else {
            "native.dispatch.add"
        };
        return vec![("Y", confirm), discard];
    }
    if view["runningFollowUp"].is_string() {
        return vec![("Enter", "native.dispatch.send_followup"), discard];
    }
    let ticket = card["ticket"].is_string();
    let mut keys = Vec::new();
    if card["linked"] == true {
        if view["policy"].is_object() {
            let enter = if view["deferred"] == true {
                "native.dispatch.wait"
            } else {
                "native.dispatch.start"
            };
            keys.push(("Enter", enter));
        } else if !ticket && view["policy"].is_null() {
            keys.push(("Y", "native.dispatch.queue"));
        }
    }
    if ticket {
        keys.push(("Esc", "native.key.back"));
        return keys;
    }
    keys.push(discard);
    if compare::eligible(view) {
        keys.push(("U", "native.dispatch.compare"));
    }
    if card["parent"].is_string() {
        keys.push(("E", "native.dispatch.revise"));
    } else {
        keys.push(("E", "native.dispatch.edit"));
        keys.push(("P", "native.dispatch.plan"));
    }
    if can_edit_items(view) {
        keys.push(("I", "native.dispatch.items"));
    }
    keys
}

pub(in crate::app::work_tui) fn draw_hints(
    mut keys: Vec<Hint>,
    locale: Locale,
    theme: Theme,
    size: (usize, usize),
    hits: &mut Hits<Target>,
) -> String {
    if let Some(index) = keys.iter().position(|(key, _)| *key == "Esc") {
        let escape = keys.remove(index);
        keys.insert(0, escape);
    }
    keys.insert(keys.len().min(2), ("?", "native.key.help"));
    let hints: Vec<_> = keys
        .into_iter()
        .map(|(key, label)| Shortcut::new(key, locale.text(label)))
        .collect();
    footer::draw_shortcuts(theme, size, hits, &hints, hints.len(), pointer::shortcut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_ui::{help::Help, mouse::Pointer};
    use kiana_tui::text::visible_width;

    fn checklist() -> Value {
        serde_json::json!({"comparisonAllowed": true, "policy": {}, "card": {
            "linked": true, "checkItems": [{"title": "README"}], "sources": [], "after": []
        }})
    }

    fn footer(view: &Value, locale: Locale, cols: usize) -> (String, Hits<Target>) {
        // The Work frame leaves two cells on each side and one for the terminal.
        let width = cols - 5;
        let mut hits = Hits::new(width, 1);
        let row = draw_hints(actions(view), locale, Theme::Plain, (width, 0), &mut hits);
        assert!(visible_width(&row) <= width);
        (row, hits)
    }

    #[test]
    fn host_must_allow_comparison_for_both_hints_and_keyboard() {
        let mut view = checklist();
        assert!(compare::eligible(&view));
        for allowed in [Value::Bool(false), Value::Null] {
            view["comparisonAllowed"] = allowed;
            assert!(!compare::eligible(&view));
            assert!(!actions(&view).iter().any(|(key, _)| *key == "U"));
            assert!(actions(&view).iter().any(|(key, _)| *key == "Enter"));
        }
    }

    #[test]
    fn running_followup_and_account_proposal_show_different_recipients() {
        let running = serde_json::json!({"runningFollowUp": "note", "card": {}});
        let account = serde_json::json!({"private": true, "card": {"device": "other"}});
        for (locale, assistant, channel) in [
            (Locale::Chinese, "Enter 发给当前助手", "Y 确认发到账号频道"),
            (
                Locale::English,
                "Enter Send to current assistant",
                "Y Send to account channel",
            ),
        ] {
            let (local, _) = footer(&running, locale, 80);
            let (remote, _) = footer(&account, locale, 80);
            assert!(local.contains(assistant), "{local}");
            assert!(remote.contains(channel), "{remote}");
        }
    }

    #[test]
    fn deferred_checklist_queues_instead_of_starting_or_comparing() {
        let mut view = checklist();
        view["deferred"] = Value::Bool(true);
        for (locale, wait, start) in [
            (Locale::Chinese, "Enter 入队等待", "Enter 开始"),
            (Locale::English, "Enter Queue and wait", "Enter Start"),
        ] {
            for cols in [80, 120] {
                let (row, _) = footer(&view, locale, cols);
                assert!(row.contains(wait), "{row}");
                assert!(!row.contains(start) && !row.contains("U □"), "{row}");
            }
        }
    }

    #[test]
    fn checklist_actions_fit_wide_and_remain_in_narrow_help() {
        let view = checklist();
        for (locale, start, compare, plan, items) in [
            (
                Locale::Chinese,
                "Enter 开始",
                "U □ 多方案比较",
                "P 只出计划",
                "I 逐项修改或批注",
            ),
            (
                Locale::English,
                "Enter Start",
                "U □ Compare options",
                "P Plan only",
                "I Edit or annotate items",
            ),
        ] {
            let (wide, hits) = footer(&view, locale, 120);
            for label in [start, compare, plan, items, "E ", "Esc ", "? "] {
                assert!(wide.contains(label), "{wide}");
            }
            let x = visible_width(wide.split_once(items).unwrap().0);
            assert_eq!(
                hits.target(Pointer::click_at(x, 0))
                    .map(|(target, _)| target),
                Some(&Target::Key("i"))
            );
            let (narrow, _) = footer(&view, locale, 80);
            for label in [start, compare, "Esc ", "? "] {
                assert!(narrow.contains(label), "{narrow}");
            }
            assert!(!narrow.contains(items), "{narrow}");
            let mut help = Help::localized(true, locale)
                .with_context("native.dispatch.actions", actions(&view));
            let lines = help.render(Theme::Plain, 79, 16);
            for (key, label) in actions(&view) {
                assert!(
                    lines
                        .iter()
                        .any(|line| line.split_whitespace().next() == Some(key)
                            && line.contains(&locale.text(label))),
                    "{lines:?}"
                );
            }
            assert!(help.key("\x1b"));
        }
    }

    #[test]
    fn restricted_cards_only_offer_applicable_actions() {
        let mut view = checklist();
        view["policy"] = Value::Null;
        let keys = |view: &Value| {
            actions(view)
                .into_iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&view), ["Y", "Esc", "E", "P", "I"]);
        view["card"]["linked"] = Value::Bool(false);
        assert_eq!(keys(&view), ["Esc", "E", "P", "I"]);
        view["card"]["linked"] = Value::Bool(true);
        view["card"]["parent"] = Value::String("prior".into());
        assert_eq!(keys(&view), ["Y", "Esc", "E"]);
        view["card"]["ticket"] = Value::String("ticket".into());
        assert_eq!(keys(&view), ["Esc"]);
        view["private"] = Value::Bool(true);
        assert_eq!(keys(&view), ["Y", "Esc"]);
    }
}
