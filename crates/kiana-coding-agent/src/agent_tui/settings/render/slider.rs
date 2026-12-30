//! Thinking effort slider, laid out in terminal columns.
use super::*;

pub(super) fn is_model(row: &Choice) -> bool {
    row.id != upstream::ADD
        && row.id != selection::SHOW_ALL
        && !row.hint.starts_with("未配置")
        && crate::agent_tui::model_list::tier_from_id(&row.id).is_none()
}

pub(super) fn line(
    options: &Efforts,
    theme: Theme,
    focused: bool,
    width: usize,
    hits: &mut Hits<Target>,
    y: usize,
) -> String {
    let selected = options.selected.min(options.levels.len().saturating_sub(1));
    let Some(level) = options.levels.get(selected).copied() else {
        return unsupported(theme, width);
    };
    let name = options.name(level);
    let title = if focused {
        "› 思考强度  "
    } else {
        "  思考强度  "
    };
    let rail_width = options.levels.len().saturating_mul(3).saturating_sub(2);
    let full_width = visible_width(title) + 2 + rail_width + 3 + visible_width(&name);
    if full_width > width {
        return compact(theme, &name, width, hits, y);
    }
    let mut text = theme.ink(if focused { Mint } else { Hint }, title);
    hits.row(visible_width(&text), y, 1, Target::Key("\x1b[D"));
    text.push_str(&theme.ink(Mint, "‹ "));
    for index in 0..options.levels.len() {
        if index > 0 {
            text.push_str(&theme.ink(if index <= selected { Mint } else { Rule }, "━━"));
        }
        let x = visible_width(&text);
        let dot = if index <= selected { "●" } else { "○" };
        hits.row(x, y, visible_width(dot), Target::Effort(index));
        text.push_str(&theme.ink(if index <= selected { Mint } else { Hint }, dot));
    }
    text.push(' ');
    hits.row(visible_width(&text), y, 1, Target::Key("\x1b[C"));
    text.push_str(&theme.ink(Mint, "›"));
    text.push(' ');
    text.push_str(&theme.ink(Strong, &name));
    text
}

fn compact(theme: Theme, name: &str, width: usize, hits: &mut Hits<Target>, y: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        hits.row(0, y, 1, Target::Key("\x1b[D"));
        return theme.ink(Mint, "‹");
    }
    let inner = clip(name, width.saturating_sub(2));
    let label = format!("‹{inner}›");
    hits.row(0, y, 1, Target::Key("\x1b[D"));
    hits.row(visible_width(&label) - 1, y, 1, Target::Key("\x1b[C"));
    theme.ink(Mint, &label)
}

pub(super) fn names(
    options: &Efforts,
    theme: Theme,
    width: usize,
    hits: &mut Hits<Target>,
    y: usize,
) -> String {
    let mut text = String::from("  档位  ");
    for (i, level) in options.levels.iter().copied().enumerate() {
        if i > 0 {
            text.push_str("  ·  ");
        }
        let name = options.name(level);
        let x = visible_width(&text);
        text.push_str(&name);
        if visible_width(&text) <= width {
            hits.row(x, y, visible_width(&name), Target::Effort(i));
        }
    }
    theme.ink(Hint, &clip(&text, width))
}

pub(super) fn unsupported(theme: Theme, width: usize) -> String {
    theme.ink(
        Hint,
        &clip("  思考强度  ○──○  这个模型不支持调整思考强度", width),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::ModelThinkingLevel as Level;
    use kiana_tui::text::strip_terminal_sequences;

    #[test]
    fn actions_and_unconfigured_rows_do_not_offer_a_slider() {
        assert!(!is_model(&Choice::new(upstream::ADD, "添加渠道", "")));
        assert!(!is_model(&Choice::new("@show-all-models", "显示全部", "")));
        assert!(!is_model(&Choice::new(
            "provider/id",
            "id",
            "未配置 · provider"
        )));
        assert!(!is_model(&Choice::new(
            crate::agent_tui::model_list::TIER_CHEAP,
            "省钱",
            "按当前任务推荐"
        )));
        assert!(is_model(&Choice::new("provider/id", "id", "provider")));
    }

    #[test]
    fn slider_uses_only_supported_levels_and_assigns_visible_hit_targets() {
        let efforts = Efforts {
            levels: vec![Level::Off, Level::Low, Level::High],
            selected: 1,
            minimum_level: None,
        };
        let mut hits = Hits::new(80, 1);
        let value = line(&efforts, Theme::Plain, false, 80, &mut hits, 0);
        assert!(value.contains("●━━●━━○"));
        assert!(value.contains("low"));
        let labels = names(&efforts, Theme::Plain, 80, &mut Hits::new(80, 1), 0);
        assert!(labels.contains("off") && labels.contains("low") && labels.contains("high"));
        assert!(!labels.contains("minimal"));
        let mut expected = Hits::new(80, 1);
        let left = visible_width("  思考强度  ");
        expected.row(left, 0, 1, Target::Key("\x1b[D"));
        for index in 0..3 {
            expected.row(left + 2 + index * 3, 0, 1, Target::Effort(index));
        }
        expected.row(left + 2 + 7 + 1, 0, 1, Target::Key("\x1b[C"));
        assert!(hits == expected);
    }

    #[test]
    fn lowest_supported_level_is_labelled_minimum_thinking_when_off_is_unavailable() {
        let efforts = Efforts {
            levels: vec![Level::Low, Level::Medium, Level::High],
            selected: 0,
            minimum_level: Some(Level::Low),
        };
        let value = line(&efforts, Theme::Plain, false, 80, &mut Hits::new(80, 1), 0);
        assert!(value.contains("最少思考"));
        assert!(!value.contains("low"));
        let labels = names(&efforts, Theme::Plain, 80, &mut Hits::new(80, 1), 0);
        assert!(labels.contains("最少思考"));
        assert!(labels.contains("medium") && labels.contains("high"));
    }

    #[test]
    fn compact_and_unsupported_fit_narrow_terminals() {
        let efforts = Efforts {
            levels: vec![Level::Low, Level::High],
            selected: 1,
            minimum_level: None,
        };
        for width in 1..=80 {
            let mut hits = Hits::new(width, 1);
            let text = line(&efforts, Theme::Plain, false, width, &mut hits, 0);
            assert!(visible_width(&text) <= width);
            assert!(visible_width(&unsupported(Theme::Plain, width)) <= width);
            if (2..20).contains(&width) {
                let plain = strip_terminal_sequences(&text);
                assert!(plain.starts_with('‹') && plain.ends_with('›'));
            }
        }
        assert!(unsupported(Theme::Plain, 80).contains("不支持调整思考强度"));
    }
}
