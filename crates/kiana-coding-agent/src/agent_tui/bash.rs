//! 输入框以 `!` 开头时直接运行命令，结果作为独立条目留在对话里。
use super::*;
use crate::terminal_ui::style::*;
use kiana_tui::text::visible_width;

pub(super) struct Running {
    pub(super) id: String,
    pub(super) command: String,
    pub(super) row: usize,
    pub(super) started: Instant,
}

pub(super) struct State {
    pub(super) mode: bool,
    pub(super) running: Option<Running>,
    pub(super) history: Vec<String>,
    pub(super) recall: Option<(usize, String)>,
    /// 命令结束后是否马上让模型继续处理。默认只记进对话。
    pub(super) follow_up: bool,
}

impl State {
    pub(super) fn new(history: Vec<String>) -> Self {
        Self {
            mode: false,
            running: None,
            history,
            recall: None,
            follow_up: false,
        }
    }

    /// 在命令历史里上下移动；返回要放回输入框的文字。
    fn recall(&mut self, up: bool, current: &str) -> Option<String> {
        if self.history.is_empty() {
            return None;
        }
        let (i, saved) = self
            .recall
            .take()
            .unwrap_or_else(|| (self.history.len(), current.to_owned()));
        let i = if up { i.saturating_sub(1) } else { i + 1 };
        if let Some(item) = self.history.get(i).cloned() {
            self.recall = Some((i, saved));
            Some(item)
        } else {
            Some(saved)
        }
    }
}

impl Ui {
    pub(super) fn enter_bash(&mut self) {
        self.bash.mode = true;
        self.bash.recall = None;
        self.paths.dismiss();
        self.notice.clear();
    }

    fn leave_bash(&mut self) {
        self.bash.mode = false;
        self.bash.recall = None;
        self.paths.dismiss();
    }

    fn bash_recall(&mut self, up: bool) {
        if let Some(text) = self.bash.recall(up, &self.draft.text) {
            self.draft = Editor::new(&text);
        }
    }

    pub(super) async fn submit_bash(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        self.ensure_writable()?;
        let command = self.draft.text.trim().to_owned();
        if command.is_empty() {
            self.notice = "请输入要运行的命令。".into();
            return Ok(());
        }
        if self.bash.running.is_some() {
            return Err("命令仍在运行，请等它结束或按 Esc 停止。".into());
        }
        self.idle()?;
        let id = Uuid::new_v4().to_string();
        let request = json!({
            "type": "bash",
            "id": id,
            "command": command,
            "excludeFromContext": false,
            "userInitiated": true,
        });
        rpc.send(&request).await.map_err(|e| e.to_string())?;
        let row = self.feed.bash_start(&command);
        self.bash.running = Some(Running {
            id,
            command: command.clone(),
            row,
            started: Instant::now(),
        });
        self.bash.mode = false;
        self.bash.recall = None;
        self.paths.dismiss();
        self.draft = Editor::default();
        self.recalled = None;
        self.notice.clear();
        self.feed.unfocus();
        self.scroll = 0;
        if self.bash.history.last().map(String::as_str) != Some(command.as_str()) {
            self.bash.history.push(command);
        }
        Ok(())
    }

    pub(super) async fn abort_bash(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        if self.bash.running.is_none() {
            return Ok(());
        }
        rpc.send(&json!({"type":"abort_bash"}))
            .await
            .map_err(|e| e.to_string())?;
        self.notice = "正在停止命令…".into();
        Ok(())
    }

    pub(super) async fn bash_key(
        &mut self,
        rpc: &mut Rpc,
        key: &str,
        _rows: usize,
        _previous: Option<PendingKey>,
    ) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        if self.bash.running.is_some() {
            if is("escape") || is("ctrl+c") && self.draft.text.is_empty() && self.images.is_empty()
            {
                return self.abort_bash(rpc).await;
            }
            if is("ctrl+c") {
                self.draft = Editor::default();
                self.bash.recall = None;
                return Ok(());
            }
            if is("enter") {
                return Err("命令仍在运行，请等它结束或按 Esc 停止。".into());
            }
            if is("pageUp") {
                self.scroll = self.scroll.saturating_add(self.page);
            } else if is("pageDown") {
                self.scroll = self.scroll.saturating_sub(self.page);
            } else if self.draft.text.is_empty() && (is("backspace") || is("delete")) {
                self.leave_bash();
            } else if !is("up") && !is("down") {
                // 运行期间可以先写下一条命令，回车时再提示等它结束。
                self.draft.key(key);
            }
            return Ok(());
        }
        if is("escape") {
            self.leave_bash();
            return Ok(());
        }
        if is("ctrl+c") {
            if self.draft.text.is_empty() {
                self.leave_bash();
            } else {
                self.draft = Editor::default();
                self.bash.recall = None;
            }
            return Ok(());
        }
        if is("enter") {
            return self.submit_bash(rpc).await;
        }
        if is("up") || is("down") {
            let up = is("up");
            if self.bash.recall.is_none() && self.draft.move_row(up, self.wrap) {
                return Ok(());
            }
            self.bash_recall(up);
            return Ok(());
        }
        if is("pageUp") {
            self.scroll = self.scroll.saturating_add(self.page);
            return Ok(());
        }
        if is("pageDown") {
            self.scroll = self.scroll.saturating_sub(self.page);
            return Ok(());
        }
        if self.draft.text.is_empty() && (is("backspace") || is("delete")) {
            self.leave_bash();
            return Ok(());
        }
        if !self.draft.text.is_empty() {
            self.bash.recall = None;
        }
        self.draft.key(key);
        Ok(())
    }

    /// 命令执行位置：远程项目、沙箱外或沙箱内。
    fn bash_location(&self) -> String {
        let english = self.locale == Locale::English;
        if !self.local_project && !self.work {
            return if english {
                "remote project".into()
            } else {
                "远程项目".into()
            };
        }
        let status = self.session.sandbox_status();
        if status.mode == "danger-full-access" {
            if english {
                "outside sandbox".into()
            } else {
                "沙箱外".into()
            }
        } else if status.available {
            if english {
                format!("in sandbox · {} · {}", status.backend, status.mode)
            } else {
                format!("沙箱内 · {} · {}", status.backend, status.mode)
            }
        } else if english {
            "outside sandbox (sandbox unavailable)".into()
        } else {
            "沙箱外（沙箱不可用）".into()
        }
    }

    pub(super) fn bash_placeholder(&self) -> String {
        let location = self.bash_location();
        if self.locale == Locale::English {
            format!("Run a command ({location})…")
        } else {
            format!("运行命令（{location}）…")
        }
    }

    pub(super) fn bash_hint(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        let active = self.paths.active(&self.draft, paths::Kind::Command) && self.draft.at_end();
        let english = self.locale == Locale::English;
        let keys = if active && w >= 38 {
            if english {
                "Tab / → insert   ↑↓ select   Esc hide"
            } else {
                "Tab / → 插入   ↑↓ 选择   Esc 收起"
            }
        } else if active {
            if english { "Tab insert" } else { "Tab 插入" }
        } else if w >= 46 {
            if english {
                "Enter run   Esc exit   ↑ history   Tab complete"
            } else {
                "Enter 运行   Esc 退出   ↑ 历史   Tab 补全"
            }
        } else if english {
            "Enter run  Esc exit"
        } else {
            "Enter 运行  Esc 退出"
        };
        hits.shortcuts(0, y, keys, pointer::shortcut);
        let location = self.bash_location();
        if w >= visible_width(keys) + visible_width(&location) + 2 {
            pair(
                &self.theme.ink(Hint, keys),
                &self.theme.ink(Hint, &location),
                w,
            )
        } else {
            self.theme.ink(Hint, keys)
        }
    }

    pub(super) fn bash_running_hint(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        let t = self.theme;
        let Some(run) = &self.bash.running else {
            return String::new();
        };
        let elapsed = run.started.elapsed();
        let phase = ["◐", "◓", "◑", "◒"][(elapsed.as_millis() / 250 % 4) as usize];
        let stop = t.key("Esc", &self.locale.text("native.key.stop"));
        let stop_width = visible_width(&stop);
        let label = if self.locale == Locale::English {
            "Running"
        } else {
            "运行命令"
        };
        let room = w
            .saturating_sub(stop_width + visible_width(label) + 14)
            .max(6);
        let command = clip(&feed::one_line(&run.command), room);
        let left = t.ink(
            Blue,
            &format!("{phase}  {label}  {command}  {}s", elapsed.as_secs()),
        );
        if let Some(x) = right_start(&left, &stop, w) {
            hits.row(x, y, stop_width, Target::Key("\x1b"));
        }
        pair(&left, &stop, w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_recalls_previous_commands_and_restores_draft() {
        let mut state = State::new(vec!["git status".into(), "ls".into()]);
        assert_eq!(state.recall(true, "draft").as_deref(), Some("ls"));
        assert_eq!(state.recall(true, "ls").as_deref(), Some("git status"));
        assert_eq!(
            state.recall(true, "git status").as_deref(),
            Some("git status")
        );
        assert_eq!(state.recall(false, "git status").as_deref(), Some("ls"));
        assert_eq!(state.recall(false, "ls").as_deref(), Some("draft"));
        assert!(state.recall.is_none());
    }

    #[test]
    fn empty_history_does_not_change_the_draft() {
        let mut state = State::new(Vec::new());
        assert_eq!(state.recall(true, "draft"), None);
        assert!(state.recall.is_none());
    }
}
