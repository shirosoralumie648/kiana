//! `/context` 的命令分派、报告与用法提示。

#![allow(clippy::await_holding_lock, reason = "两条用例共用进程级主题状态")]

mod common;

use std::sync::Mutex;

use kiana_config::settings::TuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_session::agent_session_runtime::AgentSessionRuntime;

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

#[tokio::test(flavor = "current_thread")]
async fn context_command_shows_usage_warning() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = mode(host.runtime);
        mode.test_set_editor_text("/context foo");
        mode.test_dispatch_submit("/context foo");
        common::yield_tasks(5).await;

        assert_eq!(mode.test_editor_text(), "");
        assert_eq!(mode.test_pending_user_input_count(), 0);
        assert!(mode.chat_render_text().contains("Usage: /context [all]"));
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn context_command_shows_report_in_chat() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = mode(host.runtime);
        mode.test_dispatch_submit("/context\tall");
        common::yield_tasks(5).await;

        let text = mode.chat_render_text();
        assert!(text.contains("Context Usage"), "{text}");
        assert!(text.contains("Model: faux/faux-1"), "{text}");
        assert!(text.contains("Segments"), "{text}");
        assert_eq!(mode.test_pending_user_input_count(), 0);
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}
