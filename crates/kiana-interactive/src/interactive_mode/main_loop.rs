//! 事件泵、后台检查和会话提示主循环。

use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::time::Duration;

use futures::FutureExt;
use tokio::sync::Notify;
use tokio::time::Instant;

use kiana_core::changelog::check_for_new_kiana_version;
use kiana_core::config::APP_NAME;
use kiana_resources::crash_log::{crash_log_path, take_unnotified_crash};
use kiana_session::agent_session::{AgentSessionError, PromptOptions};
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;

#[cfg(unix)]
use crate::tui_renderer::terminal_events::TerminalReadiness;

use super::lifecycle::{Cleanup, wait_for_interactive_panic};
use super::{InteractiveMode, UserInput, env_is_truthy, format_crash_timestamp};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    Render,
    Deadline,
    Input,
    Resize,
    PollTerminal,
}

/// One compatibility probe for legacy Terminal implementations that expose only poll methods.
const LEGACY_TERMINAL_INTERVAL: Duration = Duration::from_millis(50);

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

async fn next_wake(
    notify: &Notify,
    deadline: Option<Instant>,
    legacy_probe: Option<Instant>,
    input: impl Future<Output = ()>,
    resize: impl Future<Output = ()>,
) -> Wake {
    tokio::select! {
        _ = notify.notified() => Wake::Render,
        _ = wait_until(deadline) => Wake::Deadline,
        _ = wait_until(legacy_probe) => Wake::PollTerminal,
        _ = input => Wake::Input,
        _ = resize => Wake::Resize,
    }
}

/// TS `error instanceof Error ? error.message : "Unknown error occurred"`。
///
/// [`AgentSessionError`] 是 TS `Error` 的建模（`Display` 逐字等于 `error.message`），因此
/// 常规失败直接用 `Display`。空消息是唯一可区分的非 Error 形态：扩展抛出的空字符串经
/// 扩展层 `String(err)` 归一成空串，TS 走非 Error 分支显示回退串；这里保持一致。
pub(super) fn prompt_error_message(error: &AgentSessionError) -> String {
    let message = error.to_string();
    if message.is_empty() {
        "Unknown error occurred".to_string()
    } else {
        message
    }
}

impl InteractiveMode {
    /// Drive the terminal and session until shutdown or an uncaught interactive panic.
    pub async fn run(&mut self) {
        let exit = self.exit_notify();
        let pump = self.spawn_event_pump();
        let _stop_pump = Cleanup::new(move || pump.abort());
        tokio::select! {
            biased;
            _ = wait_for_interactive_panic() => self.finish_interactive_panic(),
            _ = exit.cancelled() => {},
            result = AssertUnwindSafe(self.run_session()).catch_unwind() => {
                if result.is_err() {
                    self.finish_interactive_panic();
                }
            },
        }
    }

    async fn run_session(&mut self) {
        self.init().await;
        self.spawn_background_checks();

        // 启动告警
        let (
            migrated_providers,
            startup_diagnostics,
            model_fallback_message,
            initial_message,
            initial_images,
            initial_messages,
        ) = {
            let mut inner = self.inner.borrow_mut();
            let options = &mut inner.options;
            (
                options.migrated_providers.take(),
                options.startup_diagnostics.take(),
                options.model_fallback_message.take(),
                options.initial_message.take(),
                options.initial_images.take(),
                options.initial_messages.take(),
            )
        };

        self.show_runtime_startup_warnings(
            startup_diagnostics,
            migrated_providers,
            model_fallback_message,
        );
        self.run_cockpit_first_run().await;

        if let Some(message) = initial_message.filter(|message| !message.is_empty()) {
            let session = self.session();
            let result = session
                .prompt(
                    message,
                    PromptOptions {
                        images: initial_images,
                        ..Default::default()
                    },
                )
                .await;
            if let Err(error) = result {
                self.show_error(&prompt_error_message(&error));
            }
        }

        if let Some(messages) = initial_messages {
            for message in messages {
                let session = self.session();
                let result = session.prompt(message, PromptOptions::default()).await;
                if let Err(error) = result {
                    self.show_error(&prompt_error_message(&error));
                }
            }
        }

        loop {
            let UserInput {
                text: user_input,
                images,
            } = self.get_user_input().await;
            // 第 12 周渲染核心（实验开关）：提交后先显示乐观气泡；回显由 MessageStart
            // 的 user 分支消费，150s 无回显时由 watchdog 转为可重试错误。
            if !self.is_extension_command(&user_input) {
                self.note_pending_user_submission(&user_input);
            }
            self.update_pending_messages_display();
            let session = self.session();
            let result = session
                .prompt(
                    user_input,
                    PromptOptions {
                        images: (!images.is_empty()).then_some(images),
                        ..Default::default()
                    },
                )
                .await;
            if let Err(error) = result {
                let message = prompt_error_message(&error);
                if self.note_pending_user_error(&message) {
                    self.update_pending_messages_display();
                }
                self.show_error(&message);
            }
        }
    }

    fn spawn_event_pump(&self) -> tokio::task::JoinHandle<()> {
        let weak = self.downgrade();
        let mut ui = self.inner.borrow().ui.clone();
        let notify = ui.render_notification();
        tokio::task::spawn_local(async move {
            let native_events = ui.native_events();
            #[cfg(unix)]
            let (input_ready, mut resize_ready) = {
                let readiness = TerminalReadiness::new();
                (readiness.input, readiness.resize)
            };
            #[cfg(unix)]
            let needs_probe = native_events.is_none() || input_ready.is_none();
            #[cfg(not(unix))]
            let needs_probe = native_events.is_none();
            let mut probe = needs_probe.then(|| Instant::now() + LEGACY_TERMINAL_INTERVAL);
            let mut deadline = None;
            loop {
                let input = async {
                    #[cfg(unix)]
                    if let Some(events) = native_events.as_ref().filter(|events| events.can_read())
                    {
                        if !events.input_pending() {
                            TerminalReadiness::input(&input_ready).await;
                        }
                        return;
                    }
                    #[cfg(windows)]
                    if let Some(events) = native_events.as_ref() {
                        events.input_ready().await;
                        return;
                    }
                    std::future::pending::<()>().await;
                };
                let resize = async {
                    #[cfg(unix)]
                    TerminalReadiness::resize(&mut resize_ready).await;
                    #[cfg(windows)]
                    if let Some(events) = native_events.as_ref() {
                        events.resize_ready().await;
                        return;
                    }
                    #[cfg(not(unix))]
                    std::future::pending::<()>().await;
                };
                let wake = next_wake(&notify, deadline, probe, input, resize).await;
                if matches!(wake, Wake::PollTerminal) {
                    probe = Some(Instant::now() + LEGACY_TERMINAL_INTERVAL);
                }
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                let mut mode = InteractiveMode { inner };
                if mode.inner.borrow().is_shutting_down {
                    break;
                }
                if !mode.inner.borrow().is_initialized {
                    continue;
                }
                deadline = mode.pump_ui(wake, &mut ui);
                deadline = deadline
                    .into_iter()
                    .chain(native_events.as_ref().and_then(|events| events.deadline()))
                    .min();
            }
        })
    }

    fn pump_ui(
        &mut self,
        wake: Wake,
        ui: &mut crate::tui_renderer::InteractiveTuiReference,
    ) -> Option<Instant> {
        let input = matches!(wake, Wake::Input | Wake::PollTerminal);
        let resize = matches!(wake, Wake::Resize | Wake::PollTerminal);
        self.preempt_cockpit_overlay();
        ui.dispatch_terminal_events(input, resize);
        self.pump_theme(ui);
        if self.tick_render_core() > 0 {
            self.update_pending_messages_display();
            self.request_render();
        }
        self.refresh_status_line();
        self.pump_cockpit_surfaces();
        ui.flush_pending_render();
        [
            ui.next_frame_delay().map(|delay| Instant::now() + delay),
            ui.next_theme_poll(),
            self.next_status_line_refresh(),
            self.render_core_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn spawn_background_checks(&self) {
        let offline = kiana_core::config::offline_override_enabled();
        // 模型目录刷新：15 秒后放弃（TS 用 AbortController）。
        if !offline && !env_is_truthy("KIANA_OFFLINE") {
            let session = self.session();
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                let runtime = session.model_runtime().clone();
                let result = tokio::time::timeout(
                    Duration::from_secs(15),
                    crate::model_catalog_refresh::refresh_model_catalogs(&runtime, None),
                )
                .await;
                if matches!(result, Ok(Ok(_)))
                    && let Some(inner) = weak.upgrade()
                {
                    InteractiveMode { inner }.update_available_provider_count();
                }
            });
        }

        // The core version check handles offline policy, source builds, and its 20 h cache.
        if !offline && self.settings_manager().get_updates_settings().check != Some(false) {
            let version = self.inner.borrow().version.clone();
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                let release = check_for_new_kiana_version(&version).await;
                if let Some(release) = release
                    && let Some(inner) = weak.upgrade()
                {
                    InteractiveMode { inner }.show_update_prompt(&version, release);
                }
            });
        }

        // 包更新检查
        {
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let mut mode = InteractiveMode { inner };
                let updates = mode.check_for_package_updates(offline).await;
                if !updates.is_empty() {
                    mode.show_package_update_notification(updates);
                }
                let initialized = mode.inner.borrow().is_initialized;
                if cfg!(windows) && initialized {
                    mode.update_terminal_title();
                }
            });
        }

        // tmux 键盘提示
        {
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let mode = InteractiveMode { inner };
                if let Some(warning) = mode.check_tmux_keyboard_setup().await {
                    InteractiveMode {
                        inner: Rc::clone(&mode.inner),
                    }
                    .show_warning(&warning);
                }
            });
        }
    }

    fn show_runtime_startup_warnings(
        &mut self,
        startup_diagnostics: Option<Vec<AgentSessionRuntimeDiagnostic>>,
        migrated_providers: Option<Vec<String>>,
        model_fallback_message: Option<String>,
    ) {
        if let Some(diagnostics) = startup_diagnostics {
            for diagnostic in diagnostics {
                match diagnostic.kind {
                    kiana_config::settings::DiagnosticKind::Error => {
                        self.show_error(&diagnostic.message)
                    }
                    kiana_config::settings::DiagnosticKind::Warning => {
                        self.show_warning(&diagnostic.message)
                    }
                    kiana_config::settings::DiagnosticKind::Info => {
                        self.show_status(&diagnostic.message)
                    }
                }
            }
        }

        if let Some(migrated) = migrated_providers
            && !migrated.is_empty()
        {
            self.show_warning(&format!(
                "Migrated credentials to auth.json: {}",
                migrated.join(", ")
            ));
        }

        let models_json_error = self
            .session()
            .model_runtime()
            .get_error()
            .filter(|error| !error.is_empty());
        if let Some(error) = models_json_error {
            self.show_error(&format!("models.json error: {error}"));
        }

        if let Some(message) = model_fallback_message.filter(|message| !message.is_empty()) {
            self.show_warning(&message);
        }

        let crash = take_unnotified_crash(&crash_log_path(None), None);
        if let Some(crash) = crash {
            let when = format_crash_timestamp(crash.timestamp());
            self.show_warning(&format!(
                "{APP_NAME} crashed on {when} ({}). Run /bug to report it; the crash details are attached automatically.",
                crash.message().unwrap_or("")
            ));
        }

        {
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let mut mode = InteractiveMode { inner };
                mode.maybe_warn_about_anthropic_subscription_auth().await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn idle_event_pump_wakes_only_for_notification_or_deadline() {
        let notify = Notify::new();
        let count = AtomicUsize::new(0);
        let idle = async {
            loop {
                next_wake(&notify, None, None, pending(), pending()).await;
                count.fetch_add(1, Ordering::Relaxed);
            }
        };
        assert!(
            tokio::time::timeout(Duration::from_secs(1), idle)
                .await
                .is_err()
        );
        assert_eq!(count.load(Ordering::Relaxed), 0);
        notify.notify_one();
        assert_eq!(
            next_wake(&notify, None, None, pending(), pending()).await,
            Wake::Render
        );
        let deadline = Instant::now() + Duration::from_millis(16);
        assert_eq!(
            next_wake(&notify, Some(deadline), None, pending(), pending()).await,
            Wake::Deadline
        );
        assert_eq!(Instant::now(), deadline);
    }
}
