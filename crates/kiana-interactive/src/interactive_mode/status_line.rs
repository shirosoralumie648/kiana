use std::path::Path;
use std::time::Duration;

use kiana_config::settings::schema::StatusLineType;
use kiana_config::trust::manager::ProjectTrustStore;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::components::status_line_setup::{command_payload, ops_snapshot, run_command};

use super::InteractiveMode;

#[path = "cockpit_inspector.rs"]
mod cockpit_inspector;

#[derive(Default)]
pub(super) struct StatusLineRuntime {
    inspector: cockpit_inspector::InspectorRuntime,
    session_id: String,
    next_refresh: Option<Instant>,
    pending: Option<CancellationToken>,
    untrusted_notified: bool,
    empty_command_notified: bool,
}

impl StatusLineRuntime {
    pub(super) fn cancel(&mut self) {
        if let Some(cancel) = self.pending.take() {
            cancel.cancel();
        }
        self.next_refresh = None;
    }
}

impl Drop for StatusLineRuntime {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl InteractiveMode {
    #[doc(hidden)]
    pub fn test_status_line_refresh(&mut self) {
        self.refresh_status_line();
    }

    #[doc(hidden)]
    pub fn test_footer_render(&self, width: usize) -> Vec<String> {
        use kiana_tui::tui::Component;
        self.inner.borrow().footer.borrow_mut().render(width)
    }

    #[doc(hidden)]
    pub fn test_update_terminal_title(&mut self) {
        self.update_terminal_title();
    }

    pub(super) fn refresh_status_line(&mut self) {
        let settings = self.settings_manager();
        let config = settings.get_status_line_settings();
        let session = self.session();
        let mut inner = self.inner.borrow_mut();
        if config.kind != StatusLineType::Command {
            if inner.status_line.next_refresh.is_some() {
                inner.status_line.cancel();
                inner.footer.borrow_mut().set_command_status(Vec::new());
            }
            return;
        }
        let session_id = session.session_id();
        if inner.status_line.session_id != session_id {
            inner.status_line = StatusLineRuntime::default();
            inner.status_line.session_id.clone_from(&session_id);
            inner.footer.borrow_mut().set_command_status(Vec::new());
        }
        let Some(command) = config.command.filter(|command| !command.trim().is_empty()) else {
            inner.status_line.cancel();
            inner.footer.borrow_mut().set_command_status(Vec::new());
            let notify = !inner.status_line.empty_command_notified;
            inner.status_line.empty_command_notified = true;
            drop(inner);
            if notify {
                self.show_warning("statusLine.command is empty or unavailable.");
            }
            return;
        };
        let state = &mut inner.status_line;
        state.empty_command_notified = false;
        let now = Instant::now();
        if state.pending.is_some() || state.next_refresh.is_some_and(|next| now < next) {
            return;
        }
        state.next_refresh = Some(now + Duration::from_millis(config.refresh_interval_ms.max(100)));
        let cancel = CancellationToken::new();
        state.pending = Some(cancel.clone());
        drop(inner);

        let model = session
            .model()
            .filter(|model| model.id != "unknown" || model.provider != "unknown");
        let manager = session.session_manager();
        let cwd = manager.get_cwd().to_owned();
        let agent_dir = settings.agent_dir();
        let weak = self.downgrade();
        tokio::task::spawn_local(async move {
            let trust_cwd = cwd.clone();
            let trusted = tokio::task::spawn_blocking(move || {
                ProjectTrustStore::new(&agent_dir.to_string_lossy())
                    .get(&trust_cwd)
                    .ok()
                    .flatten()
                    == Some(true)
            });
            let trusted = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                result = trusted => result.unwrap_or(false),
            };
            let frame = if trusted {
                let ops = config.include_ops.then(|| ops_snapshot(&settings));
                let context_percent = session.get_context_usage().and_then(|usage| usage.percent);
                let payload = command_payload(
                    model.as_ref().map(|model| model.id.as_str()),
                    model.as_ref().map(|model| model.provider.as_str()),
                    &cwd,
                    &session_id,
                    context_percent,
                    ops,
                );
                run_command(
                    &command,
                    Path::new(&cwd),
                    &payload,
                    config.timeout_ms,
                    &cancel,
                )
                .await
            } else {
                None
            };
            let Some(inner) = weak.upgrade().filter(|_| !cancel.is_cancelled()) else {
                return;
            };
            let mut mode = InteractiveMode { inner };
            let notify = {
                let mut inner = mode.inner.borrow_mut();
                let state = &mut inner.status_line;
                if state.session_id != session_id {
                    return;
                }
                state.pending = None;
                let notify = !trusted && !state.untrusted_notified;
                state.untrusted_notified |= !trusted;
                if !trusted {
                    inner.footer.borrow_mut().set_command_status(Vec::new());
                } else if let Some(frame) = frame {
                    inner.footer.borrow_mut().set_command_status(frame);
                }
                notify
            };
            if notify {
                mode.show_warning("Status line command disabled in an untrusted workspace.");
            }
            mode.request_render();
        });
    }

    pub(super) fn next_status_line_refresh(&self) -> Option<Instant> {
        let inner = self.inner.borrow();
        let state = &inner.status_line;
        state.next_refresh.filter(|_| state.pending.is_none())
    }
}
