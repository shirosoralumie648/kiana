//! 在终端线程分流命令、当前轮补充说明和排队的新请求。
//!
//! 模型停止流式响应后，收尾钩子可能还没返回。此时继续向当前轮写入会丢失输入，
//! 因而普通文字改为排队。只有上一轮成功结束、审批和对话框都已关闭，才尝试取队首。
use super::*;
use crate::terminal_ui::composer::{self, Action};
use crate::terminal_ui::style::*;
use kiana_tui::text::visible_width;

impl Ui {
    pub(super) fn compose_action(&mut self, action: Action) -> Result<(), String> {
        self.queue.sync_edit(self.draft.was_cleared());
        match action {
            Action::Toggle => {
                self.notice.clear();
                return self.queue.toggle();
            }
            Action::Swap if !self.images.is_empty() => {
                return Err("请先发送或移除图片，再暂存文字。".into());
            }
            Action::Swap => {
                composer::swap(&mut self.draft, &mut self.stash)?;
                self.queue.finish_edit();
            }
            Action::Take(id) => {
                if !self.images.is_empty() || !self.draft.text.is_empty() || self.draft.rejected {
                    return Err(composer::OCCUPIED.into());
                }
                self.draft = self.queue.take(id)?;
            }
        }
        self.recalled = None;
        self.scroll = 0;
        self.notice.clear();
        Ok(())
    }

    pub(super) fn ultra_keys(session: &AgentSession) -> Vec<String> {
        let settings = session.settings_manager();
        if settings.load_policy().skip_user_project_local {
            return vec!["tab".into()];
        }
        kiana_config::keybindings::KeybindingsManager::create(settings.agent_dir())
            .get_keys("app.ultra.toggle")
    }

    pub(super) fn toggle_ultra(&mut self) -> Result<(), String> {
        self.idle()?;
        self.ultra_mode = !self.ultra_mode;
        self.notice = if self.ultra_mode {
            "Ultra 开 · Enter 预览多方案任务，确认后才启动".into()
        } else {
            "Ultra 已关闭".into()
        };
        Ok(())
    }

    async fn ultra_submission(&mut self, text: &str) -> Result<(), String> {
        self.ensure_writable()?;
        self.idle()?;
        if !self.images.is_empty() || self.references.iter().any(|r| r.included(text)) {
            return Err("Ultra 任务只接受文字，请先移除附件或关闭 Ultra。".into());
        }
        if self.ultra.resume() {
            return Ok(());
        }
        let project = crate::terminal_ui::ultra::Project::agent(self.session.clone());
        self.ultra.open(project, text.trim()).await?;
        self.queue.finish_edit();
        self.draft = Editor::default();
        self.recalled = None;
        Ok(())
    }

    pub(super) async fn submit(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        if self.bash.mode {
            return self.submit_bash(rpc).await;
        }
        if self.bash.running.is_some() {
            return Err("命令仍在运行，请等它结束或按 Esc 停止。".into());
        }
        if composer::enter_edit(&mut self.queue, Some(&self.draft), !self.images.is_empty()) {
            self.queue.delete_edit();
            self.draft = Editor::default();
            self.keep_text_path = None;
            self.recalled = None;
            self.notice = "已删除排队的消息。".into();
            return Ok(());
        }
        let text = self.draft.text.clone();
        if self.keep_text_path.as_ref() != Some(&text) && text.trim_start().starts_with('/')
            || matches!(text.split_whitespace().next(), Some(":work" | ":runtime"))
        {
            self.queue.finish_edit();
            self.draft = Editor::default();
            self.recalled = None;
            Box::pin(self.command(rpc, text.trim())).await?;
        } else if self.ultra_mode && !self.events.active() && !text.trim().is_empty() {
            return Box::pin(self.ultra_submission(&text)).await;
        } else if (self.events.active() && !self.session.agent().is_streaming()
            || !self.events.active() && !self.steering.is_empty())
            && self.images.is_empty()
            && !text.trim().is_empty()
        {
            // The agent has handed control to preflight or post-run
            // hooks. It can no longer consume a live steering message.
            return self.enqueue();
        } else {
            if !text.trim().is_empty()
                && let Some(estimate) = self.stale_cache_prompt()
            {
                let pending = stale_cache::Pending::new(estimate);
                self.notice = pending.notice();
                self.stale_cache = Some(pending);
                return Ok(());
            }
            self.send(rpc, &text).await?;
            self.queue.finish_edit();
            self.keep_text_path = None;
            self.draft = Editor::default();
            self.recalled = None;
        }
        Ok(())
    }

    pub(super) fn enqueue(&mut self) -> Result<(), String> {
        self.ensure_writable()?;
        self.queue.sync_edit(self.draft.was_cleared());
        let body = self.draft.text.trim();
        if body.is_empty()
            || body.starts_with('/')
            || matches!(body.split_whitespace().next(), Some(":work" | ":runtime"))
            || !self.images.is_empty()
            || self.approval.is_some()
            || self.bash.mode
            || self.bash.running.is_some()
        {
            return Err("只可排队普通文字。当前输入已保留。".into());
        }
        self.queue.push(&self.session, &self.draft.text)?;
        self.draft = Editor::default();
        self.recalled = None;
        Ok(())
    }

    /// 返回值表示界面是否需要重绘。显示一次发送错误也算界面变化，不表示发送成功。
    pub(super) async fn dispatch(&mut self, rpc: &mut Rpc) -> bool {
        self.queue.sync_edit(self.draft.was_cleared());
        if self.events.active()
            || self.compaction.is_some()
            || !self.steering.is_empty()
            || self.bash.mode
            || self.bash.running.is_some()
            || self.queue.is_empty()
            || self.overlay_open()
            || self.approval.is_some()
            || self.exit.is_some()
        {
            return false;
        }
        let body = match self.queue.next(&self.session) {
            Ok(None) => return false,
            Ok(Some(text)) => text,
            Err(e) => {
                self.notice = e;
                return true;
            }
        };
        // send 会读取当前附件。先移出再无条件还原，既防止把新草稿的图片误发给旧请求，
        // 也保证发送失败时用户仍能继续编辑这份草稿。
        let images = std::mem::take(&mut self.images);
        let result = self.send(rpc, &body).await;
        self.images = images;
        if let Err(e) = result {
            self.queue.pause();
            self.notice = e;
        } else {
            self.queue.sent();
        }
        true
    }

    /// Offer actions for the current draft without burying Send on small
    /// terminals. Use the same labels and gaps for text and mouse targets.
    pub(super) fn composer_shortcuts(
        &self,
        w: usize,
        hits: &mut Hits<Target>,
        y: usize,
        mouse: bool,
    ) -> String {
        use crate::terminal_ui::footer::{self, Shortcut};
        let draft = !self.draft.text.is_empty();
        let mut hints = vec![Shortcut::new("Enter", self.locale.text("native.key.send"))];
        let mouse_key = if self.locale == Locale::English {
            "Shift+Drag"
        } else {
            "Shift+拖动"
        };
        if !mouse {
            hints.push(Shortcut::new(
                "Ctrl+\\",
                self.locale.text("native.key.mouse"),
            ));
        } else if !draft {
            hints.push(Shortcut::new(
                mouse_key,
                self.locale.text("native.key.select_text"),
            ));
        }
        hints.push(Shortcut::new(
            if w < 48 { "/" } else { "Ctrl+P" },
            self.locale.text("native.key.commands"),
        ));
        let files = (self.local_project, "Ctrl+T", "native.key.files");
        let tools = (
            w >= 48,
            "Ctrl+O",
            if self.feed.expanded {
                "native.key.collapse"
            } else {
                "native.key.tools"
            },
        );
        let stash = (
            draft && self.images.is_empty(),
            "Ctrl+S",
            "native.key.stash",
        );
        let history = (!self.history.is_empty(), "Ctrl+R", "native.key.history");
        let candidates = if !draft {
            [tools, history, files, stash]
        } else if self.history.is_empty() {
            [files, tools, stash, history]
        } else {
            [stash, history, files, tools]
        };
        for (enabled, key, label) in candidates {
            if enabled {
                hints.push(Shortcut::new(key, self.locale.text(label)));
            }
        }
        hints.push(Shortcut::new(
            "Ctrl+J",
            self.locale.text("native.key.newline"),
        ));
        footer::draw(
            self.theme,
            (w, y),
            hits,
            &hints,
            self.footer_status(),
            pointer::shortcut,
            |action| {
                if action == "/ultra" {
                    return None;
                }
                Some(Target::Command(match action {
                    "model" => "/model",
                    "effort" => "/effort",
                    "permissions" => "/permissions",
                    other => other,
                }))
            },
        )
    }

    pub(super) fn reading_hint(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        let mut hint = if self.feed.focused() {
            if w >= 66 {
                "Ctrl+↑↓ 浏览   Enter 展开/收起   c 复制   Esc 返回"
            } else {
                "Enter 切换   c 复制"
            }
        } else {
            "PgDn 回到最新"
        }
        .to_owned();
        if self.scroll > 0 {
            let back = if self.feed.unread {
                "End 有新内容 ↓"
            } else {
                "End 回到底部"
            };
            if visible_width(&hint) + visible_width(back) + 3 > w {
                hint.clear();
            } else {
                hint.push_str("   ");
            }
            let start = visible_width(&hint);
            hint.push_str(back);
            hits.row(start, y, visible_width(back), Target::Latest);
        }
        if self.feed.focused() {
            hits.shortcuts(0, y, &hint, pointer::shortcut);
        } else {
            hits.row(0, y, w, Target::Latest);
        }
        self.theme.ink(Hint, &clip(&hint, w))
    }

    pub(super) fn running_hint(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        let t = self.theme;
        let elapsed = self.started.elapsed();
        let phase = ["◐", "◓", "◑", "◒"][(elapsed.as_millis() / 250 % 4) as usize];
        let state = if self.approval.is_some() {
            "等待审批  ".to_owned()
        } else {
            self.progress.label(w)
        };
        let mut left = t.ink(Mint, &format!("{phase}  {state}{}s", elapsed.as_secs()));
        let stop = t.key("Esc", &self.locale.text("native.key.stop"));
        let mode = self.session.permission_mode();
        let (symbol, ink) = permission_badge(mode);
        let permission = t.ink(ink, &format!("{symbol} {}", self.locale.permission(mode)));
        let right =
            if visible_width(&left) + visible_width(&stop) + visible_width(&permission) + 5 <= w {
                format!("{stop} · {permission}")
            } else {
                stop.clone()
            };
        let gap = visible_width(&right) + 3;
        if self.approval.is_none() {
            for (key, label, input) in [("Tab", "排队", "\t"), ("Enter", "追加", "\r")] {
                let button = t.key(key, label);
                let start = visible_width(&left) + 3;
                let width = visible_width(&button);
                if start + width + gap <= w {
                    hits.row(start, y, width, Target::Key(input));
                    left.push_str("   ");
                    left.push_str(&button);
                }
            }
        }
        if let Some(x) = right_start(&left, &right, w) {
            hits.row(x, y, visible_width(&stop), Target::Key("\x1b"));
        }
        pair(&left, &right, w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(items: &[&str]) -> Queue {
        let mut queue = Queue::default();
        for item in items {
            queue.push_for_test("s", item).unwrap();
        }
        queue
    }

    #[test]
    fn agent_submit_deletes_only_explicitly_emptied_edit() {
        let mut queue = queue(&["A", "B"]);
        queue.take(1).unwrap();
        let blank = Editor::new("");
        assert!(composer::enter_edit(&mut queue, Some(&blank), false));
        queue.delete_edit();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("B"));
    }

    #[test]
    fn agent_cleared_draft_restores_original_edit() {
        let mut queue = queue(&["A", "B"]);
        queue.take(1).unwrap();
        let cleared = Editor::default();
        assert!(!composer::enter_edit(&mut queue, Some(&cleared), false));
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("A"));
        queue.sent();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("B"));
    }

    #[test]
    fn agent_saving_edit_keeps_manual_pause_and_sends_a2_b_once() {
        let mut queue = queue(&["A", "B"]);
        queue.toggle().unwrap();
        queue.take(1).unwrap();
        queue.push_for_test("s", "A2").unwrap();
        assert_eq!(queue.next_for_test("s").unwrap(), None);
        queue.toggle().unwrap();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("A2"));
        queue.sent();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("B"));
        queue.sent();
        assert_eq!(queue.next_for_test("s").unwrap(), None);
    }
}
