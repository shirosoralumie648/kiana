mod common;

use std::sync::Once;
use std::time::Duration;

use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxCore, FauxResponseStep, faux_assistant_message,
};
use kiana_ai::types::StopReason;
use kiana_config::settings::TuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_session::agent_session::PromptOptions;
use kiana_session::agent_session::fast_mode::FastModeState;
use serde_json::json;

struct Fixture {
    mode: InteractiveMode,
    faux: FauxCore,
    _temp_dir: tempfile::TempDir,
    _engine: common::TestEngine,
}

impl Fixture {
    async fn new(supports_fast_mode: bool) -> Self {
        static THEME: Once = Once::new();
        THEME.call_once(|| kiana_tui::theme::init_theme(Some("dark"), false));
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(json!({
                "fastMode": true,
                "fastModePerSessionOptIn": true,
                "memory": {"enabled": false},
            })),
            ..Default::default()
        })
        .await;
        let mut model = host.model.clone();
        model.name = "Example Model".into();
        model.compat = Some(json!({"supportsFastMode": supports_fast_mode}));
        host.runtime.session().agent().set_model(model);
        let mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                tui_mode: Some(TuiMode::Regular),
                ..Default::default()
            },
        );
        Self {
            mode,
            faux: host.faux,
            _temp_dir: host.temp_dir,
            _engine: host.engine,
        }
    }

    fn submit(&mut self, command: &str) -> String {
        let before = self.mode.chat_render_text();
        self.mode.test_set_editor_text(command);
        self.mode.test_dispatch_submit(command);
        assert_eq!(self.mode.test_editor_text(), "");
        assert_eq!(self.mode.test_pending_user_input_count(), 0);
        self.mode
            .chat_render_text()
            .strip_prefix(&before)
            .expect("command appends to the chat")
            .trim()
            .to_owned()
    }

    async fn reply_with_error_then_success(&self, error: &str) {
        self.faux.set_responses(vec![
            FauxResponseStep::Message(faux_assistant_message(
                "",
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::Error),
                    error_message: Some(error.into()),
                    ..Default::default()
                },
            )),
            FauxResponseStep::Message(faux_assistant_message("done", Default::default())),
        ]);
        self.mode
            .session()
            .prompt("Go".into(), PromptOptions::default())
            .await
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.mode.session().dispose();
    }
}

#[tokio::test]
async fn fast_toggle_sets_runtime_state() {
    common::run_local(async {
        let mut f = Fixture::new(true).await;
        let session = f.mode.session();
        assert_eq!(session.fast_mode_state(), FastModeState::Off);
        assert_eq!(f.submit("/fast on"), "Fast mode: on (Example Model)");
        assert_eq!(session.fast_mode_state(), FastModeState::On);
        assert_eq!(f.submit("/fast off"), "Fast mode: off (Example Model)");
        assert_eq!(session.fast_mode_state(), FastModeState::Off);
        assert!(session.settings_manager().get_fast_mode());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn fast_without_args_reports_three_state() {
    common::run_local(async {
        let mut f = Fixture::new(true).await;
        assert_eq!(f.submit("/fast"), "Fast mode: off (Example Model)");
        f.mode.test_handle_fast_command("on");
        assert_eq!(f.submit("/fast"), "Fast mode: on (Example Model)");
        f.reply_with_error_then_success("429 retry-after: 25").await;
        tokio::time::advance(Duration::from_millis(572_500)).await;
        assert_eq!(f.submit("/fast on"), "Fast mode: on (Example Model)");
        assert_eq!(f.submit("/fast"), "Fast mode: cooldown (28s remaining)");
    })
    .await;
}

#[tokio::test]
async fn fast_on_unsupported_model_explains() {
    common::run_local(async {
        let mut f = Fixture::new(false).await;
        assert_eq!(
            f.submit("/fast on"),
            "Fast mode is not available for Example Model"
        );
        assert_eq!(f.mode.session().fast_mode_state(), FastModeState::Off);
        assert_eq!(f.submit("/fast"), "Fast mode: off (unsupported model)");
        assert_eq!(f.submit("/fast off"), "Fast mode: off (Example Model)");
    })
    .await;
}

#[tokio::test]
async fn fast_invalid_arg_shows_usage() {
    common::run_local(async {
        let mut f = Fixture::new(true).await;
        assert_eq!(f.submit("/fast maybe"), "Usage: /fast [on|off]");
        assert_eq!(f.mode.session().fast_mode_state(), FastModeState::Off);
        f.submit("/fast on");
        assert_eq!(f.submit("/fast off extra"), "Usage: /fast [on|off]");
        assert_eq!(f.mode.session().fast_mode_state(), FastModeState::On);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn fast_on_reports_account_disable() {
    common::run_local(async {
        let mut f = Fixture::new(true).await;
        f.submit("/fast on");
        f.reply_with_error_then_success("400 Fast mode is not enabled")
            .await;
        assert_eq!(
            f.submit("/fast on"),
            "Fast mode is not enabled for this account"
        );
        assert_eq!(f.mode.session().fast_mode_state(), FastModeState::Off);
    })
    .await;
}
