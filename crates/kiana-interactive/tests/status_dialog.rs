mod common;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

#[tokio::test]
async fn uses_session_snapshots_without_submitting() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.init().await;
        let session = mode.session();
        let settings = std::path::Path::new(&host.agent_dir).join("settings.json");
        let before = std::fs::read(&settings).ok();
        let messages = session.messages();
        for name in ["status", "usage", "cost", "context"] {
            let expected = kiana_session::readonly_commands::execute_named(&session, name, "")
                .unwrap()
                .unwrap();
            mode.test_dispatch_submit(&format!("/{name}"));
            let actual = mode.test_selector_render_at(240);
            for line in expected.lines() {
                assert!(actual.contains(line), "{actual}");
            }
            match name {
                "status" => {
                    let session_file = session.session_file().expect("interactive session file");
                    let stable = actual
                        .replace(&session_file, "<session file>")
                        .replace(&session.session_id(), "<session>")
                        .replace(&host.cwd, "<cwd>");
                    insta::assert_snapshot!("default", stable);
                }
                "usage" => insta::assert_snapshot!("usage", actual),
                _ => {}
            }
            mode.test_ui_handle_input("\x1b");
            common::yield_tasks(3).await;
        }
        assert_eq!(std::fs::read(settings).ok(), before);
        assert_eq!(session.messages(), messages);
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}
