//! 忙碌时按 Ctrl+D 的三选一：在后台继续、停止、取消。
use super::*;
use crate::terminal_ui::style::{Hint, Peach};

const CHOICES: usize = 3;

fn labels(locale: Locale) -> [&'static str; CHOICES] {
    match locale {
        Locale::English => ["Continue in background", "Stop", "Cancel"],
        Locale::Chinese => ["在后台继续", "停止", "取消"],
    }
}

fn question(locale: Locale) -> &'static str {
    match locale {
        Locale::English => "A task is still running. What would you like to do?",
        Locale::Chinese => "还有任务在运行，要怎么办？",
    }
}

fn hint(locale: Locale) -> &'static str {
    match locale {
        Locale::English => "↑↓ select, Enter confirm, Esc cancel",
        Locale::Chinese => "↑↓ 选择，Enter 确认，Esc 取消",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Prompt {
    pub(super) choice: usize,
}

impl Ui {
    pub(super) fn persistent_session(&self) -> Option<String> {
        let name = std::env::var("KIANA_TERMINAL_SESSION").ok()?;
        (!name.is_empty() && crate::app::terminal_auto::keep_alive_enabled()).then_some(name)
    }

    pub(super) fn exit_unfinished(&self) -> bool {
        self.busy()
            || !self.dialogs.is_empty()
            || !self.approvals.cards.is_empty()
            || self.approvals.active()
            || self.approval.is_some()
            || !self.events.pending_ids().is_empty()
    }

    pub(super) fn request_exit(&mut self) {
        if self.persistent_session().is_some() && self.exit_unfinished() {
            self.exit_prompt = Some(Prompt { choice: 0 });
        } else {
            self.exit = Some(Exit::Quit);
        }
    }

    pub(super) async fn exit_prompt_key(&mut self, rpc: &mut Rpc, key: &str) -> Result<(), String> {
        let Some(prompt) = self.exit_prompt.as_ref() else {
            return Ok(());
        };
        let mut choice = prompt.choice;
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            self.exit_prompt = None;
            return Ok(());
        }
        if matches_key(key, "left") || matches_key(key, "up") {
            choice = (choice + CHOICES - 1) % CHOICES;
        } else if matches_key(key, "right") || matches_key(key, "down") || matches_key(key, "tab") {
            choice = (choice + 1) % CHOICES;
        } else if let Some(index) = ["1", "2", "3"].iter().position(|k| key == *k) {
            choice = index;
        } else if matches_key(key, "enter") {
            self.exit_prompt = None;
            return self.exit_prompt_choose(rpc, choice).await;
        }
        if let Some(prompt) = self.exit_prompt.as_mut() {
            prompt.choice = choice;
        }
        Ok(())
    }

    async fn exit_prompt_choose(&mut self, rpc: &mut Rpc, choice: usize) -> Result<(), String> {
        match choice {
            0 => self.continue_in_background()?,
            1 => self.stop_and_quit().await,
            _ => {}
        }
        Ok(())
    }

    fn continue_in_background(&mut self) -> Result<(), String> {
        let name = self
            .persistent_session()
            .ok_or_else(|| "当前不是常驻终端会话。".to_string())?;
        detach_session(&name).map_err(|error| format!("无法在后台继续：{error}"))
    }

    async fn stop_and_quit(&mut self) {
        let session = self.session.clone();
        if !crate::terminal_ui::signals::settle_after_abort(&session).await {
            kiana_config::logging::log(
                kiana_config::logging::LogLevel::Warn,
                "kiana::terminal",
                "停止时等待任务收尾超时，直接退出。",
            );
        }
        self.exit = Some(Exit::Quit);
    }

    pub(super) fn exit_prompt_click(&mut self, index: usize) {
        if let Some(prompt) = self.exit_prompt.as_mut() {
            prompt.choice = index.min(CHOICES - 1);
        }
    }

    pub(super) fn exit_prompt_frame(&mut self, cols: usize, rows: usize) -> String {
        let t = self.theme;
        let choice = self.exit_prompt.map_or(0, |prompt| prompt.choice);
        let mut lines = vec![t.ink(Peach, question(self.locale)), String::new()];
        for (index, label) in labels(self.locale).iter().enumerate() {
            let mark = if index == choice { "▸" } else { " " };
            lines.push(format!("{mark} {}. {label}", index + 1));
        }
        lines.push(String::new());
        lines.push(t.ink(Hint, hint(self.locale)));
        for index in 0..CHOICES {
            self.hits.row(
                0,
                index + 2,
                cols.saturating_sub(1),
                Target::ExitChoice(index),
            );
        }
        t.frame(&lines, cols, rows, None)
    }

    pub(super) fn sync_terminal_status(&mut self, waiting: bool, minutes: u64) {
        let Some(path) = std::env::var_os("KIANA_TERMINAL_STATUS") else {
            return;
        };
        let status = if waiting {
            "waiting"
        } else if self.busy() {
            "working"
        } else if self.feed.empty() {
            "idle"
        } else {
            "done"
        };
        let enabled = self
            .session
            .settings_manager()
            .get_terminal_title_settings()
            .enabled;
        let title = self
            .locale
            .agent_title(enabled, waiting, self.busy(), minutes)
            .unwrap_or_default();
        let signature = format!("{status}\n{minutes}\n{title}");
        if self.status_sync.as_deref() == Some(signature.as_str()) {
            return;
        }
        match write_terminal_status(std::path::Path::new(&path), status, minutes, &title) {
            Ok(()) => self.status_sync = Some(signature),
            Err(error) => kiana_config::logging::log(
                kiana_config::logging::LogLevel::Debug,
                "kiana::terminal",
                &format!("状态写入失败：{error}"),
            ),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn detach_session(name: &str) -> std::io::Result<()> {
    kiana_server::daemon::terminal_session::detach(name)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn detach_session(_name: &str) -> std::io::Result<()> {
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn write_terminal_status(
    path: &std::path::Path,
    status: &str,
    minutes: u64,
    title: &str,
) -> std::io::Result<()> {
    kiana_server::daemon::terminal_session::update_status(path, status, minutes, title)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn write_terminal_status(
    _path: &std::path::Path,
    _status: &str,
    _minutes: u64,
    _title: &str,
) -> std::io::Result<()> {
    Ok(())
}
