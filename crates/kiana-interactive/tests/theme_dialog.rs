mod common;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_tui::text::strip_terminal_sequences;
use serde_json::json;

fn snapshot_text(text: &str) -> String {
    strip_terminal_sequences(text)
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn preview_apply_cancel() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let temp = tempfile::tempdir().unwrap();
        let custom = temp.path().join("custom.json");
        std::fs::write(
            &custom,
            r##"{"name":"custom","colors":{"accent":"#123456"}}"##,
        )
        .unwrap();
        let settings = json!({"theme":"dark","themePaths":[custom]});
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(settings.clone()),
            ..Default::default()
        })
        .await;
        let path = std::path::Path::new(&host.agent_dir).join("settings.json");
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.init().await;
        let original = std::fs::read(&path).unwrap();
        mode.test_dispatch_submit("/theme");
        let entered = mode.test_selector_render_text();
        assert!(
            entered.contains("(builtin)") && entered.contains("islands-dark"),
            "{entered}"
        );
        insta::assert_snapshot!("enter", snapshot_text(&entered));
        mode.test_ui_handle_input("\x1b[B");
        common::yield_tasks(5).await;
        assert_eq!(
            kiana_tui::theme::current_theme_name().as_deref(),
            Some("light")
        );
        let preview = mode.test_selector_render_text();
        assert_ne!(preview, entered);
        insta::assert_snapshot!("preview", snapshot_text(&preview));
        assert_eq!(std::fs::read(&path).unwrap(), original);
        mode.test_ui_handle_input("\x1b");
        common::yield_tasks(5).await;
        assert_eq!(
            kiana_tui::theme::current_theme_name().as_deref(),
            Some("dark")
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        mode.test_dispatch_submit("/theme nosuch");
        assert!(mode.chat_render_text().contains("Unknown theme: nosuch"));
        assert_eq!(std::fs::read(&path).unwrap(), original);
        mode.test_dispatch_submit("/theme");
        mode.test_ui_handle_input("\x1b[A");
        common::yield_tasks(5).await;
        let custom_preview = mode.test_selector_render_text();
        assert!(custom_preview.contains("custom") && custom_preview.contains("(custom)"));
        mode.test_ui_handle_input("\r");
        common::yield_tasks(8).await;
        assert_eq!(
            kiana_tui::theme::current_theme_name().as_deref(),
            Some("custom")
        );
        let mut expected = kiana_json::parse(&String::from_utf8(original).unwrap()).unwrap();
        expected["theme"] = json!("custom");
        assert_eq!(
            kiana_json::parse(&std::fs::read_to_string(&path).unwrap()).unwrap(),
            expected
        );
        mode.test_dispatch_submit("/theme");
        insta::assert_snapshot!("saved", snapshot_text(&mode.test_selector_render_text()));
        let saved = std::fs::read(&path).unwrap();
        let lock = kiana_config::atomic_file::acquire_lock_sync_with_retry(&path).unwrap();
        for _ in 0..3 {
            mode.test_ui_handle_input("\x1b[B");
            common::yield_tasks(5).await;
        }
        assert_eq!(
            kiana_tui::theme::current_theme_name().as_deref(),
            Some("system")
        );
        mode.test_ui_handle_input("\r");
        common::yield_tasks(8).await;
        assert_eq!(
            kiana_tui::theme::current_theme_name().as_deref(),
            Some("custom")
        );
        assert!(!mode.test_has_active_selector());
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        drop(lock);
        let hidden = mode.test_hide_thinking_block();
        mode.test_send_to_active_editor("\x14");
        common::yield_tasks(8).await;
        assert_ne!(mode.test_hide_thinking_block(), hidden);
    })
    .await;
}
