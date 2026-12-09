mod common;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use serde_json::json;

async fn snapshot(settings: serde_json::Value) -> String {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(settings),
            ..Default::default()
        })
        .await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.init().await;
        let path = std::path::Path::new(&host.agent_dir).join("settings.json");
        let before = std::fs::read(&path).unwrap();
        mode.test_dispatch_submit("/hooks");
        mode.test_ui_handle_input("d");
        mode.test_ui_handle_input("a");
        mode.test_ui_handle_input("\r");
        assert_eq!(std::fs::read(path).unwrap(), before);
        assert_eq!(host.faux.state().call_count(), 0);
        mode.test_selector_render_text()
    })
    .await
}

#[tokio::test]
async fn lists_event_matcher_and_command() {
    let text = snapshot(
        json!({"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"command":"echo inspect"}]}]}}),
    )
    .await;
    assert!(text.contains("PreToolUse") && text.contains("Bash") && text.contains("echo inspect"));
    insta::assert_snapshot!("configured", text);
}

#[tokio::test]
async fn empty_panel() {
    insta::assert_snapshot!("empty", snapshot(json!({})).await);
}
