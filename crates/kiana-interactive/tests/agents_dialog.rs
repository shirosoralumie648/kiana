mod common;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

#[tokio::test]
async fn reports_agents_and_empty_state() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(host.runtime, InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())), ..Default::default()
        });
        mode.test_dispatch_submit("/agents");
        insta::assert_snapshot!("empty", mode.test_selector_render_text());
        mode.test_ui_handle_input("\x1b");
        common::yield_tasks(3).await;
        let directory = std::path::Path::new(&host.agent_dir).join("agents");
        std::fs::create_dir(&directory).unwrap();
        for (name, model, tools) in [("auditor", "inherit", "[read, grep]"), ("writer", "faux-2", "[write]")] {
            std::fs::write(directory.join(format!("{name}.md")), format!(
                "---\nname: {name}\ndescription: Test agent\nmodel: {model}\ntools: {tools}\n---\nPrompt\n"
            )).unwrap();
        }
        mode.test_dispatch_submit("/agents");
        let text = mode.test_selector_render_text();
        assert!(text.contains("auditor") && text.contains("grep") && text.contains("faux-2"));
        insta::assert_snapshot!("configured", text);
        assert_eq!(host.faux.state().call_count(), 0);
    }).await;
}
