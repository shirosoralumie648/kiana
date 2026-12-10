mod common;

use std::time::Duration;
use tokio::sync::Mutex;

use kiana_config::settings::schema::DoubleEscapeAction;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

static THEME: Mutex<()> = Mutex::const_new(());

fn mode(host: common::RuntimeHost) -> (InteractiveMode, tempfile::TempDir, common::TestEngine) {
    mode_with_terminal(host, common::TestTerminal::new())
}

fn mode_with_terminal(
    host: common::RuntimeHost,
    terminal: common::TestTerminal,
) -> (InteractiveMode, tempfile::TempDir, common::TestEngine) {
    kiana_tui::theme::init_theme(Some("dark"), false);
    let mode = InteractiveMode::new(
        host.runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(terminal)),
            ..Default::default()
        },
    );
    (mode, host.temp_dir, host.engine)
}

fn seed(mode: &InteractiveMode) -> String {
    mode.session().with_session_manager_mut(|manager| {
        manager
            .append_message(common::user_msg("Earlier question"))
            .unwrap();
        let earlier = manager
            .append_message(common::assistant_msg("Earlier answer"))
            .unwrap();
        manager
            .append_message(common::user_msg("Last question"))
            .unwrap();
        manager
            .append_message(common::assistant_msg("Last answer"))
            .unwrap();
        earlier
    })
}

#[tokio::test(flavor = "current_thread")]
async fn rewind_command_mounts_the_rewind_selector() {
    let _theme = THEME.lock().await;
    common::run_local(async {
        let (mut mode, _temp, _engine) = mode(common::runtime_host(Default::default()).await);
        // Startup in these fixtures must not install tools or contact release services.
        unsafe { std::env::set_var("KIANA_OFFLINE", "1") };
        mode.init().await;
        let earlier = seed(&mode);
        mode.session().with_session_manager_mut(|manager| {
            let original = manager.get_leaf_id().unwrap().to_string();
            manager.branch(&earlier).unwrap();
            manager
                .append_message(common::user_msg("Other branch"))
                .unwrap();
            manager.branch(&original).unwrap();
        });

        mode.test_dispatch_submit("/rewind");
        assert!(mode.test_has_active_selector());
        let selector = mode.test_selector_render_text();
        for label in [
            "Last question",
            "Code + conversation",
            "Conversation only",
            "Code only",
            "Cancel",
        ] {
            assert!(selector.contains(label), "{selector}");
        }
        assert!(!selector.contains("Other branch"), "{selector}");

        mode.test_ui_handle_input("\r");
        mode.test_ui_handle_input("\x1b[B");
        mode.test_ui_handle_input("\r");
        tokio::task::yield_now().await;
        assert!(!mode.test_has_active_selector());
        assert_eq!(mode.session_manager().get_leaf_id(), Some(earlier.as_str()));
        assert_eq!(mode.test_editor_text(), "Last question");
        assert_eq!(mode.test_last_status_message(), "2 messages reverted");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn checkpoint_list_and_alias_work_on_an_empty_session() {
    let _theme = THEME.lock().await;
    common::run_local(async {
        let (mut mode, _temp, _engine) = mode(common::runtime_host(Default::default()).await);
        for command in [
            "/checkpoint list",
            "/rewind list",
            "/rewind show",
            "/checkpoint",
        ] {
            mode.test_dispatch_submit(command);
            assert!(mode.test_last_status_message().contains("No checkpoints"));
            assert!(!mode.test_has_active_selector());
        }
        mode.test_dispatch_submit("/rewind invalid");
        assert!(mode.chat_render_text().contains("Usage: /rewind"));
        mode.test_dispatch_submit("/undo");
        assert_eq!(mode.test_last_status_message(), "No user turn to undo");
        seed(&mode);
        mode.test_dispatch_submit("/checkpoint");
        assert!(mode.test_has_active_selector());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn undo_command_reports_the_reverted_messages() {
    let _theme = THEME.lock().await;
    common::run_local(async {
        let (mut mode, _temp, _engine) = mode(common::runtime_host(Default::default()).await);
        let earlier = seed(&mode);
        mode.test_dispatch_submit("/undo");
        tokio::task::yield_now().await;
        assert_eq!(mode.session_manager().get_leaf_id(), Some(earlier.as_str()));
        assert_eq!(mode.test_last_status_message(), "2 messages reverted");
        assert!(
            mode.chat_render_text()
                .contains("Only the conversation was reverted.")
        );
        mode.session().with_session_manager_mut(|manager| {
            manager
                .append_message(common::user_msg("Single message"))
                .unwrap();
        });
        mode.test_dispatch_submit("/undo");
        tokio::task::yield_now().await;
        assert_eq!(mode.test_last_status_message(), "1 message reverted");
    })
    .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn double_escape_mounts_once_within_500_ms() {
    let _theme = THEME.lock().await;
    common::run_local(async {
        let (mut mode, _temp, _engine) = mode(common::runtime_host(Default::default()).await);
        seed(&mode);
        let settings = mode.settings_manager();
        settings.set_double_escape_action(DoubleEscapeAction::Rewind);

        mode.test_set_editor_text("draft");
        mode.test_handle_escape();
        mode.test_handle_escape();
        assert!(!mode.test_has_active_selector());
        mode.test_set_editor_text("");
        mode.test_handle_escape();
        tokio::time::advance(Duration::from_millis(501)).await;
        mode.test_handle_escape();
        assert!(!mode.test_has_active_selector());

        settings.set_double_escape_action(DoubleEscapeAction::None);
        mode.test_handle_escape();
        mode.test_handle_escape();
        assert!(!mode.test_has_active_selector());
        settings.set_double_escape_action(DoubleEscapeAction::Rewind);
        mode.test_handle_escape();
        tokio::time::advance(Duration::from_millis(500)).await;
        mode.test_handle_escape();
        assert!(mode.test_has_active_selector());
        let address = mode.test_selector_child_address();
        mode.test_handle_escape();
        mode.test_handle_escape();
        assert_eq!(mode.test_selector_child_address(), address);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn purge_defaults_to_dry_run_and_apply_moves_to_trash() {
    let _theme = THEME.lock().await;
    common::run_local(async {
        let host = common::runtime_host(Default::default()).await;
        let sessions = std::path::Path::new(&host.agent_dir).join("sessions");
        let other_project = sessions.join("--project--");
        std::fs::create_dir_all(&other_project).unwrap();
        let expired = other_project.join("expired.jsonl");
        std::fs::write(&expired, r#"{"type":"session","id":"expired","cwd":"/project","timestamp":"2025-01-01T00:00:00Z"}"#).unwrap();
        std::fs::File::options().write(true).open(&expired).unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1)).unwrap();
        let terminal = common::TestTerminal::new();
        let input = terminal.queued_input_handle();
        let (mut mode, _temp, _engine) = mode_with_terminal(host, terminal);
        unsafe { std::env::set_var("KIANA_OFFLINE", "1") };
        mode.init().await;

        mode.test_dispatch_submit("/sessions purge");
        tokio::task::yield_now().await;
        assert!(expired.exists());
        assert!(mode.chat_render_text().contains("dry run. 1 candidate(s)"));

        input.borrow_mut().push("\x1b".into());
        mode.test_dispatch_submit("/sessions purge --apply");
        tokio::task::yield_now().await;
        assert!(expired.exists());
        assert!(mode.chat_render_text().contains("Session purge cancelled"));

        mode.test_dispatch_submit("/sessions purge --apply");
        tokio::task::yield_now().await;
        assert!(!expired.exists());
        assert!(std::fs::read_dir(sessions.join(".trash")).unwrap().any(|run| {
            run.unwrap().path().join("--project--/expired.jsonl").is_file()
        }));
        assert!(mode.chat_render_text().contains("Moved 1 of 1 candidate(s)"));
    }).await;
}
