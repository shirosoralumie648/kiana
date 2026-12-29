//! Work 标签忙时按 Ctrl+D 的三选一：在后台继续、停止、取消。
use super::*;
use crate::terminal_ui::locale::Locale;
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

#[derive(Clone, Copy)]
pub(super) struct Prompt {
    pub(super) choice: usize,
}

impl Ui {
    pub(super) fn sync_session_status(
        &self,
        screen: &Screen,
        pending: usize,
        working: bool,
        minutes: u64,
        title: Option<&str>,
    ) {
        let has_draft = self
            .drafts
            .values()
            .chain(self.stashes.values())
            .any(|draft| !draft.text.is_empty())
            || !self.queue.is_empty()
            || self.form.is_some();
        screen.sync_session_status(
            pending > 0 || self.approvals.active(),
            working,
            has_draft,
            !self.history.is_empty(),
            minutes,
            title,
        );
    }

    pub(super) fn persistent_session(&self) -> Option<String> {
        let name = std::env::var("KIANA_TERMINAL_SESSION").ok()?;
        (!name.is_empty() && crate::app::terminal_auto::keep_alive_enabled()).then_some(name)
    }

    pub(super) fn exit_unfinished(&self) -> bool {
        self.busy() || !self.approvals.cards.is_empty()
    }

    pub(super) fn request_exit(&mut self) {
        if self.persistent_session().is_some() && self.exit_unfinished() {
            self.exit_prompt = Some(Prompt { choice: 0 });
        } else {
            self.quit = true;
        }
    }

    pub(super) async fn exit_prompt_key(&mut self, key: &str) {
        let Some(prompt) = self.exit_prompt.as_ref() else {
            return;
        };
        let mut choice = prompt.choice;
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            self.exit_prompt = None;
            return;
        }
        if matches_key(key, "left") || matches_key(key, "up") {
            choice = (choice + CHOICES - 1) % CHOICES;
        } else if matches_key(key, "right") || matches_key(key, "down") || matches_key(key, "tab") {
            choice = (choice + 1) % CHOICES;
        } else if let Some(index) = ["1", "2", "3"].iter().position(|k| key == *k) {
            choice = index;
        } else if matches_key(key, "enter") {
            self.exit_prompt = None;
            self.exit_prompt_choose(choice).await;
            return;
        }
        if let Some(prompt) = self.exit_prompt.as_mut() {
            prompt.choice = choice;
        }
    }

    async fn exit_prompt_choose(&mut self, choice: usize) {
        match choice {
            0 => {
                if let Some(name) = self.persistent_session()
                    && let Err(error) = detach_session(&name)
                {
                    self.message = format!("无法在后台继续：{error}");
                }
            }
            1 => {
                let session = self.session.clone();
                if !crate::terminal_ui::signals::settle_after_abort(&session).await {
                    kiana_config::logging::log(
                        kiana_config::logging::LogLevel::Warn,
                        "kiana::terminal",
                        "停止时等待任务收尾超时，直接退出。",
                    );
                }
                self.quit = true;
            }
            _ => {}
        }
    }

    pub(super) fn exit_or_approval_frame(&mut self, cols: usize, rows: usize) -> Option<String> {
        if self.exit_prompt.is_some() {
            return Some(self.exit_prompt_frame(cols, rows));
        }
        self.approvals.frame(self.theme, cols, rows)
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
        t.frame(&lines, cols, rows, None)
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
