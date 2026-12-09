mod common;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

fn snapshot_text(text: &str) -> String {
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn tabs_filter_and_close() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::with_size(80, 70))),
                ..Default::default()
            },
        );
        mode.init().await;
        mode.test_dispatch_submit("/help");
        let general = mode.test_selector_render_text().replace(&host.cwd, "<cwd>");
        assert!(general.contains("f2  /work board"));
        assert!(general.contains("Jump to previous user prompt"));
        assert!(general.contains("Jump to next user prompt"));
        let general = general
            .replace("ctrl+shift+up, ", "")
            .replace("ctrl+shift+down, ", "");
        insta::assert_snapshot!("general", general);
        mode.test_ui_handle_input("\t");
        let commands = mode.test_selector_render_text();
        assert!(commands.contains("/autocompact"));
        assert!(commands.contains("/usage"));
        for command in ["/fleet", "/workflow", "/charter", "/side", "/sessions"] {
            assert!(
                commands.contains(command),
                "{command} is missing from /help"
            );
        }
        insta::assert_snapshot!("commands", snapshot_text(&commands));
        mode.test_ui_handle_input("query-with-no-matches");
        assert!(
            mode.test_selector_render_text()
                .contains("No commands match")
        );
        mode.test_ui_handle_input("\x1b");
        common::yield_tasks(3).await;
        assert!(!mode.test_has_active_selector());
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test]
async fn narrow_commands_scroll_without_shortening_names() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::with_size(40, 15))),
                ..Default::default()
            },
        );
        mode.init().await;
        mode.test_dispatch_submit("/help");
        mode.test_ui_handle_input("\t");
        let commands = mode.test_selector_render_at(40);
        assert!(
            commands
                .lines()
                .all(|line| kiana_tui::text::visible_width(line) <= 40)
        );
        assert!(commands.contains("/autocompact  "));
        insta::assert_snapshot!("narrow_40", snapshot_text(&commands));
        mode.test_ui_handle_input("\x1b[B");
        assert_ne!(mode.test_selector_render_at(40), commands);
    })
    .await;
}
