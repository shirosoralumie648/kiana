mod common;

use kiana_config::settings::TuiMode;
use kiana_interactive::components::status_indicator::StatusIndicatorKind;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_session::agent_session::AgentSessionEvent;

#[tokio::test(flavor = "current_thread")]
async fn status_line_shows_hook_message() {
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                tui_mode: Some(TuiMode::Regular),
                ..Default::default()
            },
        );
        mode.init().await;
        mode.test_show_status_kind(StatusIndicatorKind::Working);
        let render_status = |mode: &InteractiveMode| {
            assert!(mode.test_editor_slot_text().contains("Working"));
            ["Working".to_owned(), mode.test_status_container_text()]
                .into_iter()
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let original = render_status(&mode);

        mode.test_handle_event(&AgentSessionEvent::HookStarted {
            hook_event: "PreToolUse".to_owned(),
            status_message: Some("running linters".to_owned()),
        })
        .await;
        let running = render_status(&mode);
        assert!(running.contains("running linters"));
        assert_eq!(
            mode.test_active_status_kind(),
            Some(StatusIndicatorKind::Working)
        );
        mode.test_handle_event(&AgentSessionEvent::HookFinished {
            hook_event: "PostToolUse".to_owned(),
        })
        .await;
        assert!(
            mode.test_status_container_text()
                .contains("running linters")
        );

        mode.test_handle_event(&AgentSessionEvent::HookFinished {
            hook_event: "PreToolUse".to_owned(),
        })
        .await;
        let finished = render_status(&mode);
        assert_eq!(finished, original);
        assert!(!finished.contains("running linters"));
        assert_eq!(
            mode.test_active_status_kind(),
            Some(StatusIndicatorKind::Working)
        );
        insta::assert_snapshot!(
            "status_line_shows_hook_message",
            format!("Before [{original}]\nHook started [{running}]\nHook finished [{finished}]",)
        );
        mode.session().dispose();
    })
    .await;
}
