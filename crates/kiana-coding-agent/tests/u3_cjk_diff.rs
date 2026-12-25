use kiana_tui::TerminalColorMode;
use kiana_tui::text::{strip_terminal_sequences, visible_width};

#[test]
fn highlights_only_changed_chinese_tokens_and_aligns_numbered_rows() {
    // Theme selection also respects terminal preferences. Exercise both
    // independently without changing process-wide env in the test harness.
    const MODE: &str = "KIANA_TEST_CJK_DIFF_MODE";
    let Ok(mode) = std::env::var(MODE) else {
        for mode in ["plain", "color"] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    test_name!("highlights_only_changed_chinese_tokens_and_aligns_numbered_rows"),
                ])
                .env(MODE, mode)
                .env_remove("FORCE_COLOR")
                .env_remove("NO_COLOR");
            if mode == "plain" {
                child.env("NO_COLOR", "1");
            } else {
                child.env("FORCE_COLOR", "3");
            }
            let result = child.output().unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{mode}: {result:?}"
            );
        }
        return;
    };
    let dark = &kiana_tui::theme::list_available_themes(&[]).themes[0];
    let theme = dark.resolve(Some(TerminalColorMode::Truecolor)).unwrap();
    kiana_tui::theme::set_theme_instance(theme);
    let diff = kiana_tools::edit_diff::generate_diff_string("请输入密码继续\n", "请输入账号继续\n");
    let rendered = kiana_coding_agent::render_diff(&diff.diff, None);
    let rows: Vec<_> = rendered.lines().collect();
    assert_eq!(rows.len(), 2, "{rendered:?}");
    for (row, changed) in rows.iter().zip(["密码", "账号"]) {
        if mode == "color" {
            assert!(
                row.contains(&format!("请输入\x1b[7m{changed}\x1b[27m继续")),
                "{row:?}"
            );
        } else {
            assert!(!row.contains('\x1b'), "{row:?}");
        }
        let plain = strip_terminal_sequences(row);
        assert!(plain.ends_with(&format!("请输入{changed}继续")), "{row:?}");
    }
    assert_eq!(visible_width(rows[0]), visible_width(rows[1]));
    assert_eq!(visible_width("请输入密码继续"), 14);
}
