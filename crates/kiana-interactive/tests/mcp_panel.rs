mod common;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_tui::text::strip_terminal_sequences;

#[tokio::test]
async fn lists_config_without_writes() {
    let agent_dir = tempfile::tempdir().unwrap();
    // This test runs alone in its integration binary and sets the override before starting the host.
    unsafe { std::env::set_var("KIANA_CODING_AGENT_DIR", agent_dir.path()) };
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(host.runtime, InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())), ..Default::default()
        });
        mode.init().await;
        let path = agent_dir.path().join("mcp.json");
        std::fs::write(&path, "{}").unwrap();
        mode.test_dispatch_submit("/mcp");
        insta::assert_snapshot!("empty", strip_terminal_sequences(&mode.test_selector_render_text()));
        let config = r#"{"mcpServers":{"alpha":{"command":"alpha-server"},"beta":{"url":"https://example.test"},"gamma":{"type":"custom-protocol","url":"https://example.test"}}}"#;
        std::fs::write(&path, config).unwrap();
        mode.test_dispatch_submit("/mcp");
        let text = strip_terminal_sequences(&mode.test_selector_render_at(160))
            .replace(agent_dir.path().to_str().unwrap(), "<agent>");
        for value in ["alpha-server", "https://example.test", "custom-protocol", "tools: unknown"] {
            assert!(text.contains(value), "{text}");
        }
        insta::assert_snapshot!("configured", text);
        mode.test_ui_handle_input("e");
        mode.test_ui_handle_input("\r");
        mode.test_ui_handle_input("e");
        mode.test_ui_handle_input("\r");
        assert_eq!(std::fs::read_to_string(path).unwrap(), config);
        assert_eq!(host.faux.state().call_count(), 0);
    }).await;
}
