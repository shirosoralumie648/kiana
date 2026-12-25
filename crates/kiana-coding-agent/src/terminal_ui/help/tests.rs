use super::*;
use kiana_tui::text::{strip_terminal_sequences, visible_width};

fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn descriptions_share_display_column_with_chinese_and_long_keys() {
    for work in [false, true] {
        let rendered = Help::new(work);
        let key_width = ITEMS
            .iter()
            .filter(|i| if work { i.work } else { i.agent })
            .map(|i| visible_width(&rendered.key_label(i)))
            .max()
            .unwrap();
        for item in ITEMS.iter().filter(|i| if work { i.work } else { i.agent }) {
            let key = rendered.key_label(item);
            let description = rendered.locale.text(item.description);
            let rows = item_lines(&key, &description, 80, key_width);
            let prefix = format!(
                "    {}{}  ",
                key,
                " ".repeat(key_width - visible_width(&key))
            );
            assert!(rows[0].starts_with(&prefix), "{}: {}", item.key, rows[0]);
            assert_eq!(visible_width(&prefix), 4 + key_width + 2);
            assert!(rows.iter().all(|row| visible_width(row) <= 80));
            assert_eq!(
                compact(&rows.join("")),
                compact(&format!("{key}{description}"))
            );
        }
    }
}

#[test]
fn narrow_rows_wrap_every_key_and_description_and_scroll_to_end() {
    for work in [false, true] {
        let rendered = Help::new(work);
        for width in [2, 8, 12, 20, 40] {
            let key_width = ITEMS
                .iter()
                .filter(|i| if work { i.work } else { i.agent })
                .map(|i| visible_width(&rendered.key_label(i)))
                .max()
                .unwrap();
            for item in ITEMS.iter().filter(|i| if work { i.work } else { i.agent }) {
                let key = rendered.key_label(item);
                let description = rendered.locale.text(item.description);
                let rows = item_lines(&key, &description, width, key_width);
                assert!(
                    rows.iter().all(|row| visible_width(row) <= width),
                    "{} {width}: {rows:?}",
                    item.key
                );
                assert_eq!(
                    compact(&rows.join("")),
                    compact(&format!("{key}{description}")),
                    "{} at {width}",
                    item.key
                );
            }
            let mut help = Help::new(work);
            help.render(Theme::Plain, width, 5);
            assert_eq!(help.width.get(), width);
            help.key("\x1bOF");
            let end = help.render(Theme::Plain, width, 5);
            assert_eq!(help.offset.get(), help.lines().len().saturating_sub(3));
            assert!(end.iter().all(|row| visible_width(row) <= width));
        }
    }
}

#[test]
fn help_filters_scrolls_and_closes() {
    let mut help = Help::new(false);
    help.key("模");
    help.key("型");
    let rows = help.render(Theme::Plain, 80, 24).join("\n");
    assert!(rows.contains("/model"));
    assert!(!rows.contains("Ctrl+G"));
    assert!(help.key("\x1b"));
    let mut help = Help::new(true);
    for _ in 0..50 {
        help.key("\x1b[B");
    }
    assert!(help.offset.get() > 0);
    help.key("\x1b[A");
    assert!(help.offset.get() < help.lines().len());
}

#[test]
fn resize_and_wheel_clamp_to_visible_capacity() {
    let mut help = Help::new(true);
    help.render(Theme::Plain, 80, 5);
    help.key("\x1bOF");
    assert_eq!(help.offset.get(), help.lines().len() - 3);
    help.wheel(super::super::mouse::Gesture::Up);
    assert_eq!(help.offset.get(), help.lines().len() - 4);
    help.wheel(super::super::mouse::Gesture::Down);
    assert_eq!(help.offset.get(), help.lines().len() - 3);
    help.render(Theme::Plain, 80, 24);
    assert_eq!(help.offset.get(), help.lines().len().saturating_sub(22));
    help.key("\x1bOH");
    assert_eq!(help.offset.get(), 0);
    help.key("\x1b[6~");
    assert_eq!(help.offset.get(), 22.min(help.max_offset()));
    help.key("\x1b[5~");
    assert_eq!(help.offset.get(), 0);
    assert!(help.key("\x03"));
}

#[test]
fn work_and_agent_specific_help_remains_searchable() {
    let mut work = Help::new(true);
    work.query = Editor::new("项目与连接");
    assert!(
        work.lines()
            .iter()
            .any(|(_, text)| text.contains("work link"))
    );
    work.query = Editor::new("kiana work --classic");
    assert!(
        work.lines()
            .iter()
            .any(|(_, text)| text.contains("--classic"))
    );
    let mut agent = Help::new(false);
    agent.query = Editor::new("/copy");
    assert!(agent.lines().iter().any(|(_, text)| text.contains("/copy")));
}

#[test]
fn help_respects_viewport_and_tab_specific_entries() {
    for (width, height) in [(80, 24), (20, 5), (1, 2), (0, 5)] {
        let rows = Help::new(true).render(Theme::Plain, width, height);
        assert!(rows.len() <= height);
        assert!(rows.iter().all(|row| visible_width(row) <= width));
        assert!(
            rows.iter()
                .all(|row| !strip_terminal_sequences(row).contains('\x1b'))
        );
    }
    assert!(
        Help::new(false)
            .lines()
            .iter()
            .any(|(_, line)| line.contains("Shift+Tab"))
    );
    assert!(
        Help::new(true)
            .lines()
            .iter()
            .any(|(_, line)| line.contains("Shift+Tab"))
    );
}
