use kiana_tui::TerminalColorMode;
use kiana_tui::text::{strip_terminal_sequences, visible_width};

#[test]
fn highlights_only_changed_chinese_tokens_and_aligns_numbered_rows() {
    let dark = &kiana_tui::theme::list_available_themes(&[]).themes[0];
    let theme = dark.resolve(Some(TerminalColorMode::Truecolor)).unwrap();
    kiana_tui::theme::set_theme_instance(theme);
    let diff = kiana_tools::edit_diff::generate_diff_string("请输入密码继续\n", "请输入账号继续\n");
    let rendered = kiana_interactive::render_diff(&diff.diff, None);
    let rows: Vec<_> = rendered.lines().collect();
    assert_eq!(rows.len(), 2, "{rendered:?}");
    for (row, changed) in rows.iter().zip(["密码", "账号"]) {
        assert!(
            row.contains(&format!("请输入\x1b[7m{changed}\x1b[27m继续")),
            "{row:?}"
        );
        let plain = strip_terminal_sequences(row);
        assert!(plain.ends_with(&format!("请输入{changed}继续")), "{row:?}");
    }
    assert_eq!(visible_width(rows[0]), visible_width(rows[1]));
    assert_eq!(visible_width("请输入密码继续"), 14);
}
