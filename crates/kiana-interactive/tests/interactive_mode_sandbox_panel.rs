//! `/sandbox` command routing, status rendering and session overrides in the TUI.

#![allow(
    clippy::await_holding_lock,
    reason = "Tests share process-wide theme state"
)]

mod common;

use std::sync::Mutex;

use kiana_config::settings::TuiMode;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session::panel_commands::{PANEL_COMMANDS, SANDBOX_COMMAND_USAGE};
use serde_json::json;

static THEME_LOCK: Mutex<()> = Mutex::new(());

fn mode(runtime: AgentSessionRuntime) -> InteractiveMode {
    InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            tui_mode: Some(TuiMode::Regular),
            ..Default::default()
        },
    )
}

async fn submit(mode: &mut InteractiveMode, command: &str) -> String {
    let before = mode.chat_render_text();
    mode.test_set_editor_text(command);
    mode.test_dispatch_submit(command);
    common::yield_tasks(5).await;
    assert_eq!(mode.test_editor_text(), "");
    assert_eq!(mode.test_pending_user_input_count(), 0);
    mode.chat_render_text()
        .strip_prefix(&before)
        .expect("panel output is appended to the chat")
        .trim()
        .to_string()
}

#[tokio::test(flavor = "current_thread")]
async fn sandbox_panel_registration_routes_bare_and_status_to_the_tui() {
    let command = PANEL_COMMANDS
        .iter()
        .find(|command| command.name == "sandbox")
        .unwrap();
    assert!(command.tui);

    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = mode(host.runtime);
        let bare = submit(&mut mode, "/sandbox").await;
        assert_eq!(submit(&mut mode, "/sandbox\tstatus").await, bare);
        for field in [
            "Sandbox",
            "mode:",
            "requestedMode:",
            "backend:",
            "requestedBackend:",
            "platform:",
            "available:",
        ] {
            assert!(
                bare.lines()
                    .any(|line| line.trim_start().starts_with(field)),
                "{bare}"
            );
        }
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn sandbox_panel_renders_mode_backend_and_reset_results() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(json!({
                "permissions": {"mode": "workspace"},
                "sandbox": {"mode": "workspace-write"},
            })),
            ..Default::default()
        })
        .await;
        let mut mode = mode(host.runtime);
        let session = mode.session();
        let configured = session.sandbox_status();
        assert_eq!(configured.mode, "workspace-write");

        let changed = submit(&mut mode, "/sandbox mode read-only").await;
        assert!(changed.contains("mode: read-only"), "{changed}");
        assert_eq!(session.sandbox_status().mode, "read-only");

        let backend = submit(&mut mode, "/sandbox backend auto").await;
        assert!(backend.contains("requestedBackend: auto"), "{backend}");
        assert_eq!(
            session.sandbox_resolution().origins["sandbox.backend"],
            ConfigLayerSource::Session
        );

        let reset = submit(&mut mode, "/sandbox reset").await;
        assert!(reset.contains("mode: workspace-write"), "{reset}");
        assert_eq!(session.sandbox_status(), configured);
        assert!(
            !session
                .sandbox_resolution()
                .origins
                .contains_key("sandbox.backend")
        );
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn sandbox_panel_renders_usage_warning_for_invalid_arguments() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = mode(host.runtime);
        let session = mode.session();
        let before = session.sandbox_status();
        let warning = submit(&mut mode, "/sandbox reset extra").await;
        let warning = warning.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(warning.contains(SANDBOX_COMMAND_USAGE), "{warning}");
        assert_eq!(session.sandbox_status(), before);
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}
