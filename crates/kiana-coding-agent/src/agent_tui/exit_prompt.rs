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
    closeout: bool,
}

impl Ui {
    pub(super) fn sync_session_status(
        &self,
        screen: &Screen,
        waiting: bool,
        minutes: u64,
        title: Option<&str>,
    ) {
        let init_running = self.init.as_ref().is_some_and(init::Draft::running);
        let waiting = waiting
            || self.init.is_some() && !init_running
            || self.goal_awaiting_confirmation()
            || self.setup_github.is_some()
            || self.context_review.is_some()
            || self.image_prompt.is_some()
            || self.model_quote_pending()
            || self.stale_cache.is_some();
        let working = self.busy()
            || self.compaction.is_some()
            || !self.steering.is_empty()
            || self.goal.pending()
            || init_running;
        let has_draft = !self.draft.text.is_empty()
            || !self.images.is_empty()
            || !self.references.is_empty()
            || !self.queue.is_empty()
            || self.side.has_local_content()
            || self.stale_cache_resend.is_some()
            || self.plan_editor.is_some()
            || self.upstream.is_some()
            || self
                .recalled
                .as_ref()
                .is_some_and(|(_, draft)| !draft.text.is_empty())
            || self
                .stash
                .as_ref()
                .is_some_and(|draft| !draft.text.is_empty())
            || self.originals.recall.has_data()
            || self.sessions.has_drafts();
        screen.sync_session_status(
            waiting,
            working,
            has_draft,
            !self.feed.empty(),
            minutes,
            title,
        );
    }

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
            self.exit_prompt = Some(Prompt {
                choice: 0,
                closeout: false,
            });
        } else if !self.exit_unfinished()
            && self.direct_agent()
            && !self.session.is_read_only()
            && !self.background.paid.is_empty()
            && self.background.paid != self.background.confirmed
        {
            self.background.decision = self.background.paid.clone();
            self.exit_prompt = Some(Prompt {
                choice: 1,
                closeout: true,
            });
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
            let closeout = prompt.closeout;
            self.exit_prompt = None;
            if closeout {
                return Box::pin(self.decide_closeout(choice)).await;
            }
            return self.exit_prompt_choose(rpc, choice).await;
        }
        if let Some(prompt) = self.exit_prompt.as_mut() {
            prompt.choice = choice;
        }
        Ok(())
    }

    async fn exit_prompt_choose(&mut self, _rpc: &mut Rpc, choice: usize) -> Result<(), String> {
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
        let closeout = self.exit_prompt.is_some_and(|p| p.closeout);
        let (title, choices, help) = if closeout {
            let title = match self.locale {
                Locale::Chinese => "后台任务可能继续收费，要怎么办？",
                Locale::English => {
                    "Background tasks may keep incurring charges. What should happen?"
                }
            };
            (title, self.closeout_labels(), self.closeout_hint())
        } else {
            (
                question(self.locale),
                labels(self.locale),
                hint(self.locale),
            )
        };
        let mut lines = vec![t.ink(Peach, title), String::new()];
        for (index, label) in choices.iter().enumerate() {
            let mark = if index == choice { "▸" } else { " " };
            lines.push(format!("{mark} {}. {label}", index + 1));
        }
        lines.push(String::new());
        lines.push(t.ink(Hint, help));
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
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn detach_session(name: &str) -> std::io::Result<()> {
    kiana_server::daemon::terminal_session::detach(name)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn detach_session(_name: &str) -> std::io::Result<()> {
    Ok(())
}
