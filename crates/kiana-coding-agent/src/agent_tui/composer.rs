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
        match action {
            Action::Toggle => {
                self.notice.clear();
                return self.queue.toggle();
            }
            Action::Swap if !self.images.is_empty() => {
                return Err("请先发送或移除图片，再暂存文字。".into());
            }
            Action::Swap => composer::swap(&mut self.draft, &mut self.stash)?,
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
        self.idle()?;
        if !self.images.is_empty() || self.references.iter().any(|r| r.included(text)) {
            return Err("Ultra 任务只接受文字，请先移除附件或关闭 Ultra。".into());
        }
        if self.ultra.resume() {
            return Ok(());
        }
        let project = crate::terminal_ui::ultra::Project::agent(self.session.clone());
        self.ultra.open(project, text.trim()).await?;
        self.draft = Editor::default();
        self.recalled = None;
        Ok(())
    }

    pub(super) async fn submit(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        let text = self.draft.text.clone();
        if self.keep_text_path.as_ref() != Some(&text) && text.trim_start().starts_with('/')
            || matches!(text.split_whitespace().next(), Some(":work" | ":runtime"))
        {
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
            self.send(rpc, &text).await?;
            self.keep_text_path = None;
            self.draft = Editor::default();
            self.recalled = None;
        }
        Ok(())
    }

    pub(super) fn enqueue(&mut self) -> Result<(), String> {
        let body = self.draft.text.trim();
        if body.is_empty()
            || body.starts_with('/')
            || matches!(body.split_whitespace().next(), Some(":work" | ":runtime"))
            || !self.images.is_empty()
            || self.approval.is_some()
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
        if self.events.active()
            || self.compaction.is_some()
            || !self.steering.is_empty()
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
        let gap = if w < 99 { "  " } else { "   " };
        let paint = |items: &[(&str, &str)]| {
            items
                .iter()
                .map(|(key, name)| self.theme.key(key, name))
                .collect::<Vec<_>>()
                .join(gap)
        };
        let mut right = vec![("Enter", "发送")];
        if w >= 68 && (!mouse || w >= 88) {
            right.insert(0, ("Ctrl+J", "换行"));
        }
        let r = paint(&right);
        let mut left = if self.scroll > 0 {
            vec![("PgDn", "回到最新")]
        } else if w < 48 {
            vec![("/", "命令")]
        } else {
            vec![("Ctrl+P", "命令")]
        };
        let draft = !self.draft.text.is_empty();
        let ultra =
            self.local_project && !self.work && self.ultra_keys.iter().any(|key| key == "tab");
        if self.scroll == 0 {
            let choices = [
                (!mouse, "Ctrl+\\", "恢复点击"),
                (
                    w >= 48,
                    "Ctrl+O",
                    if self.feed.expanded {
                        "折叠工具"
                    } else {
                        "工具输出"
                    },
                ),
                (
                    ultra,
                    "Tab",
                    if self.ultra_mode {
                        "Ultra 开"
                    } else {
                        "Ultra"
                    },
                ),
                (mouse && !draft, "Shift+拖动", "选字"),
                (draft && self.images.is_empty(), "Ctrl+S", "暂存"),
                (draft && !self.history.is_empty(), "Ctrl+R", "历史"),
                (self.local_project, "Ctrl+T", "文件"),
                (!self.feed.empty(), "Ctrl+↑", "浏览"),
                (!draft && !self.history.is_empty(), "Ctrl+R", "历史"),
                (mouse && draft, "Shift+拖动", "选字"),
                (
                    !draft && !self.work && self.session.session_file().is_some(),
                    "Ctrl+G",
                    "会话",
                ),
            ];
            for (enabled, key, name) in choices {
                if enabled {
                    left.push((key, name));
                    if right_start(&paint(&left), &r, w).is_none() {
                        left.pop();
                    }
                }
            }
        }
        let l = paint(&left);
        let mut register = |mut x, items: Vec<(&str, &str)>| {
            for (key, name) in items {
                let n = visible_width(key) + 1 + visible_width(name);
                if x + n <= w
                    && let Some(action) = pointer::shortcut(key)
                {
                    hits.row(x, y, n, action)
                }
                x += n + gap.len();
            }
        };
        register(0, left);
        if let Some(x) = right_start(&l, &r, w) {
            register(x, right)
        }
        pair(&l, &r, w)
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
        let right = t.key("Esc", "停止");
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
            hits.row(x, y, visible_width(&right), Target::Key("\x1b"));
        }
        pair(&left, &right, w)
    }
}
