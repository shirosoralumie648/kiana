//! Exercise the real focus and renderer transitions with legacy terminal input.

mod common;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_tui::{text::strip_terminal_sequences, tui::TuiMode};

async fn press(mode: &mut InteractiveMode, key: &str) {
    mode.test_ui_handle_input(key);
    common::yield_tasks(20).await;
    mode.test_ui_render_now();
}

async fn assert_composer_receives_input(mode: &mut InteractiveMode, route: &str) {
    assert!(!mode.test_has_active_selector(), "{route}");
    assert_eq!(mode.test_tui_mode(), TuiMode::Regular, "{route}");
    let draft = mode.test_editor_text();
    press(mode, "x").await;
    assert_eq!(mode.test_editor_text(), format!("{draft}x"), "{route}");
    press(mode, "\x7f").await;
    assert_eq!(mode.test_editor_text(), draft, "{route}");
}

#[tokio::test(flavor = "current_thread")]
async fn cockpit_shortcuts_restore_the_main_screen_and_composer_draft() {
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::default()).await;
        let terminal = common::TestTerminal::with_size(120, 26);
        let output = terminal.output_handle();
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(terminal)),
                ..Default::default()
            },
        );
        mode.init().await;
        mode.test_ui_render_now();
        assert_eq!(mode.test_tui_mode(), TuiMode::Regular);
        assert!(strip_terminal_sequences(&output.borrow()).contains("Ready"));
        mode.test_set_editor_text("abc");
        press(&mut mode, "\x05").await;
        press(&mut mode, "\x02").await;
        press(&mut mode, "\x0b").await;
        assert_eq!(mode.test_editor_text(), "ab");
        assert_eq!(mode.test_tui_mode(), TuiMode::Regular);

        mode.test_set_editor_text("未发送的草稿");
        let editor = mode.test_ui_focus_identity();
        assert!(editor.is_some());

        press(&mut mode, "\x1bk").await;
        assert_eq!(mode.test_tui_mode(), TuiMode::Fullscreen);
        assert!(
            strip_terminal_sequences(&mode.test_ui_screen_lines().join("\n"))
                .contains("Command palette")
        );
        press(&mut mode, "\x1bk").await;
        assert_eq!(mode.test_tui_mode(), TuiMode::Regular);
        assert_eq!(mode.test_ui_focus_identity(), editor);

        press(&mut mode, "\x1bb").await;
        assert_eq!(mode.test_tui_mode(), TuiMode::Fullscreen);
        assert!(strip_terminal_sequences(&mode.test_ui_screen_lines().join("\n")).contains("Plan"));
        press(&mut mode, "s").await;
        assert_eq!(mode.test_editor_text(), "未发送的草稿s");
        press(&mut mode, "\x7f").await;
        assert_eq!(mode.test_editor_text(), "未发送的草稿");
        press(&mut mode, "\x1bw").await;
        press(&mut mode, "\x1b[C").await;
        assert!(
            strip_terminal_sequences(&mode.test_ui_screen_lines().join("\n")).contains("Changes")
        );
        press(&mut mode, "\x1bb").await;
        assert_eq!(mode.test_tui_mode(), TuiMode::Regular);
        assert_eq!(mode.test_ui_focus_identity(), editor);
        assert_eq!(mode.test_editor_text(), "未发送的草稿");
        assert!(output.borrow().contains("\x1b[?1049l"));

        for (filter, title) in [
            ("permissions", "Permissions"),
            ("tasks", "Background tasks"),
            ("settings", "Auto-compact"),
            ("config", "Auto-compact"),
        ] {
            press(&mut mode, "\x1bk").await;
            for letter in filter.chars() {
                press(&mut mode, &letter.to_string()).await;
            }
            press(&mut mode, "\r").await;
            assert!(mode.test_has_active_selector(), "{filter}");
            let panel = mode.test_selector_render_text();
            assert!(panel.contains(title), "{filter}: {panel}");
            if filter == "permissions" {
                press(&mut mode, "\t").await;
                press(&mut mode, "m").await;
                assert!(
                    mode.test_selector_render_text()
                        .contains("Select permission mode")
                );
                press(&mut mode, "\x1b").await;
            }
            press(&mut mode, "\x1b").await;
            assert_eq!(mode.test_editor_text(), "未发送的草稿", "{filter}");
            assert_composer_receives_input(&mut mode, filter).await;
        }

        for command in ["/settings", "/config"] {
            mode.test_dispatch_submit(command);
            common::yield_tasks(20).await;
            assert!(mode.test_selector_render_text().contains("Auto-compact"));
            press(&mut mode, "\x1b").await;
            assert_composer_receives_input(&mut mode, command).await;
        }
    })
    .await;
}
