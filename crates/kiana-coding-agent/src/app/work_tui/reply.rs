//! 个人工作台只订阅本终端发起的一轮对话。浏览器和终端共享完成记录，草稿和流式预览各自保存。
//! 预览可能被截断、重试或撤销。最终内容由工作台同步，不能把预览当作已完成的答复写入历史。
use super::*;
use kiana_ai::types::AssistantMessageEvent;
use kiana_session::AgentSessionEvent;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Preview {
    text: String,
    stage: String,
    changed: bool,
}

impl Preview {
    fn update(&mut self, event: &AgentSessionEvent) {
        match event {
            AgentSessionEvent::MessageStart { message } if message.role() == "assistant" => {
                self.text.clear();
                self.stage.clear();
            }
            AgentSessionEvent::MessageUpdate {
                message,
                assistant_message_event: AssistantMessageEvent::TextDelta { delta, .. },
            } if message.role() == "assistant" => {
                // 上限以字节计。末尾放不下完整 UTF-8 字符时截在前一字符的边界上。
                let room = Editor::LIMIT.saturating_sub(self.text.len());
                if room == 0 {
                    return;
                }
                self.text
                    .push_str(&delta[..delta.floor_char_boundary(room.min(delta.len()))]);
                self.stage.clear();
            }
            AgentSessionEvent::ToolExecutionStart { .. } => self.stage = "正在使用工具".into(),
            AgentSessionEvent::CompactionStart { .. } => self.stage = "正在整理上下文".into(),
            AgentSessionEvent::AutoRetryStart {
                attempt,
                max_attempts,
                ..
            } => {
                self.text.clear();
                self.stage = format!("正在重试 {attempt}/{max_attempts}");
            }
            _ => return,
        }
        self.changed = true;
    }
}

struct Subscription(Box<dyn Fn() + Send + Sync>);

impl Drop for Subscription {
    fn drop(&mut self) {
        self.0();
    }
}

pub(super) struct Reply {
    pub(super) job: tokio::task::JoinHandle<Result<String>>,
    _listener: Subscription,
    preview: Arc<Mutex<Preview>>,
    started: Instant,
    second: u64,
}

impl Reply {
    pub(super) fn changed(&mut self) -> bool {
        let second = self.started.elapsed().as_secs();
        let tick = self.second != second;
        self.second = second;
        let mut preview = self.preview.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut preview.changed) || tick
    }

    pub(super) fn label(&self) -> String {
        let lock = self.preview.lock().unwrap_or_else(|e| e.into_inner());
        let stage = if lock.stage.is_empty() {
            "正在回复"
        } else {
            &lock.stage
        };
        format!("{stage}  {}s", self.started.elapsed().as_secs())
    }

    pub(super) fn text(&self) -> String {
        let lock = self.preview.lock().unwrap_or_else(|e| e.into_inner());
        if lock.text.is_empty() {
            "正在处理…".into()
        } else {
            crate::terminal_ui::clean(&lock.text)
        }
    }
}

impl Ui {
    pub(super) fn send_home(&mut self, text: &str, addressed: bool) -> Result<()> {
        // Match AgentSession::prompt_at_desk before reserving a turn or discarding the draft.
        if text.len() > 16_384 {
            self.draft().unfold_all();
            return Err("管家单条消息限 16 KiB，请分段发送。草稿已保留。".into());
        }
        if text.starts_with(['/', ':', '!']) {
            return Err("管家只接收普通文字。请按 Ctrl+P 查看工作台命令。".into());
        }
        if self.pending.is_some() {
            if self.page != Page::Home || addressed {
                return Err("管家正在回复，草稿已保留。回到首页可以排队。".into());
            }
            self.queue.push(&self.session, text)?;
            return Ok(());
        }
        if self.model().is_none() {
            return Err("请先用 /model 选择模型，草稿已保留。".into());
        }
        if self.page != Page::Home {
            self.root(Page::Home);
        }
        self.begin_reply(text)
    }

    /// 先向共享工作台预留对话，再订阅事件并启动本地任务。若另一个客户端已经占用，
    /// 预留会直接失败，此时没有需要撤销的监听器，队首也尚未被移除。
    fn begin_reply(&mut self, text: &str) -> Result<()> {
        self.client.begin_terminal(text)?;
        self.sync_chat();
        let preview = Arc::new(Mutex::new(Preview::default()));
        let sink = preview.clone();
        let listener = self.session.subscribe(Arc::new(move |event| {
            sink.lock().unwrap_or_else(|e| e.into_inner()).update(event);
        }));
        let message = text.to_owned();
        let client = self.client.clone();
        self.pending = Some(Reply {
            job: tokio::task::spawn_local(async move {
                Box::pin(client.answer_terminal(message)).await
            }),
            _listener: Subscription(listener),
            preview,
            started: Instant::now(),
            second: 0,
        });
        Ok(())
    }

    pub(super) fn stop_reply(&mut self) -> bool {
        if !self.client.stop_turn() {
            return false;
        }
        self.queue.pause();
        self.message = "正在停止管家的回答…".into();
        true
    }

    pub(super) async fn completed(&mut self) {
        let Some(reply) = self.pending.take() else {
            return;
        };
        // A background response can settle in the same poll as a form
        // submission. Keep the actionable validation error on that form.
        let foreground = (self.form.is_some() && !self.message.is_empty())
            .then(|| std::mem::take(&mut self.message));
        let outcome = reply
            .job
            .await
            .unwrap_or_else(|_| Err("本次回复中断。".into()));
        match self.client.finish_terminal(outcome) {
            Ok(()) => {
                self.message = if self.page == Page::Home {
                    String::new()
                } else {
                    "管家已回复 · F1 查看".into()
                };
            }
            Err(error) => {
                self.queue.pause();
                self.message = error;
                let home = self.draft_for(&Page::Home);
                let input = std::mem::take(&mut self.waiting);
                if self
                    .drafts
                    .get(&home)
                    .is_none_or(|e| e.text.is_empty() && !e.rejected)
                {
                    self.drafts.insert(home, Editor::new(input));
                } else {
                    self.retry = Some(input);
                    self.message.push_str("  回首页按 Ctrl+R 可取回原文。");
                }
            }
        }
        self.sync_chat();
        if self.session.has_dispatch_card() || self.session.has_private_brief() {
            self.queue.pause();
            if self.session.has_dispatch_card()
                && self.page == Page::Home
                && self.form.is_none()
                && self.cmd.is_none()
                && self.search.is_none()
                && self.draft().text.is_empty()
            {
                if let Err(error) = self.open_card(None, None) {
                    self.message = error;
                }
            } else {
                self.message = "有待核对的派工卡。用 /dispatch 查看，新对话会替换草稿。".into();
            }
        }
        if let Some(message) = foreground {
            self.message = message;
        }
    }

    pub(super) fn dispatch(&mut self) -> bool {
        if self.queue.is_empty()
            || self.pending.is_some()
            || self.client.busy()
            || self.page != Page::Home
            || self.cmd.is_some()
            || self.form.is_some()
            || self.search.is_some()
            || self.quit
        {
            return false;
        }
        // 队列保存的是发给个人管家的原文。即使中途切换过团队，也不重新解析成成员指令。
        let outcome = self.queue.next(&self.session).and_then(|next| {
            let Some(text) = next else { return Ok(false) };
            self.begin_reply(&text)?;
            self.queue.sent();
            Ok(true)
        });
        outcome.unwrap_or_else(|e| {
            self.message = e;
            self.queue.pause();
            true
        })
    }
}
