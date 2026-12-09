mod common;

use tokio::sync::Mutex;

use kiana_ext_api::types::ExtensionMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_session::agent_session::ExtensionBindings;

static THEME: Mutex<()> = Mutex::const_new(());

async fn fixture() -> (InteractiveMode, tempfile::TempDir, common::TestEngine) {
    kiana_tui::theme::init_theme(Some("dark"), false);
    let host = common::runtime_host(Default::default()).await;
    let session = host.runtime.session();
    session.with_session_manager_mut(|manager| {
        manager
            .append_message(common::user_msg("Main question"))
            .unwrap();
        manager
            .append_message(common::assistant_msg("Main answer"))
            .unwrap();
    });
    session
        .bind_extensions(ExtensionBindings {
            mode: Some(ExtensionMode::Tui),
            ..Default::default()
        })
        .await;
    let mode = InteractiveMode::new(
        host.runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            ..Default::default()
        },
    );
    (mode, host.temp_dir, host.engine)
}

#[tokio::test(flavor = "current_thread")]
async fn side_exit_discards_and_restores_parent() {
    let _theme = THEME.lock().await;
    common::run_local(async {
        let (mut mode, _temp, _engine) = fixture().await;
        let session = mode.session();
        let parent_id = session.session_id();
        let parent_path = session.session_file().unwrap();
        let bytes = std::fs::read(&parent_path).unwrap();
        let modified = std::fs::metadata(&parent_path).unwrap().modified().unwrap();
        let tools = session.get_active_tool_names();

        mode.test_set_editor_text("Parent draft");
        mode.test_dispatch_submit("/side");
        let side_id = session.session_id();
        let side_path = std::path::PathBuf::from(session.session_file().unwrap());
        assert_ne!(side_id, parent_id);
        assert!(session.get_active_tool_names().is_empty());
        assert!(mode.test_editor_text().is_empty());
        assert!(
            mode.test_last_status_message()
                .contains("Side conversation boundary.")
        );
        let saved = std::fs::read_to_string(&side_path).unwrap();
        let boundary: serde_json::Value =
            serde_json::from_str(saved.lines().nth(1).unwrap()).unwrap();
        assert_eq!(boundary["customType"], "kiana.side.boundary");
        assert_eq!(boundary["data"]["parentSessionId"], parent_id);
        assert_eq!(std::fs::read(&parent_path).unwrap(), bytes);
        assert_eq!(
            std::fs::metadata(&parent_path).unwrap().modified().unwrap(),
            modified
        );

        mode.test_dispatch_submit("/side");
        assert_eq!(session.session_id(), side_id);
        assert!(mode.chat_render_text().contains("already active"));

        mode.test_dispatch_submit("/side exit");
        assert_eq!(session.session_id(), parent_id);
        assert_eq!(session.get_active_tool_names(), tools);
        assert_eq!(mode.test_editor_text(), "Parent draft");
        assert!(mode.chat_render_text().contains("Main answer"));
        assert!(!side_path.exists());
        assert_eq!(std::fs::read(&parent_path).unwrap(), bytes);
        assert_eq!(
            std::fs::metadata(&parent_path).unwrap().modified().unwrap(),
            modified
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn side_save_keeps_the_file_and_reopens() {
    let _theme = THEME.lock().await;
    common::run_local(async {
        let (mut mode, _temp, _engine) = fixture().await;
        let session = mode.session();
        let parent = session.session_id();
        mode.test_dispatch_submit("/side");
        let saved = session.session_file().unwrap();
        session.with_session_manager_mut(|manager| {
            manager
                .append_message(common::user_msg("Side question"))
                .unwrap();
            manager
                .append_message(common::assistant_msg("Side answer"))
                .unwrap();
        });
        mode.test_dispatch_submit("/side save");
        assert_eq!(session.session_id(), parent);
        assert!(
            mode.test_last_status_message()
                .contains("Side conversation saved")
        );
        assert!(
            std::fs::read_to_string(&saved)
                .unwrap()
                .contains("kiana.side.summary")
        );
        assert!(!mode.chat_render_text().contains("Side answer"));
        mode.test_dispatch_submit("/side");
        assert_ne!(session.session_file().as_deref(), Some(saved.as_str()));
        mode.test_dispatch_submit("/side exit");
        assert!(std::path::Path::new(&saved).exists());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn side_exit_reports_a_missing_parent_without_discarding() {
    let _theme = THEME.lock().await;
    common::run_local(async {
        let (mut mode, _temp, _engine) = fixture().await;
        let session = mode.session();
        let parent_path = session.session_file().unwrap();
        mode.test_dispatch_submit("/side");
        let side_path = session.session_file().unwrap();

        std::fs::remove_file(parent_path).unwrap();
        mode.test_dispatch_submit("/side exit");
        assert_eq!(session.session_file().as_deref(), Some(side_path.as_str()));
        assert!(std::path::Path::new(&side_path).is_file());
        assert!(
            mode.chat_render_text()
                .contains("parent session file is missing")
        );
    })
    .await;
}
