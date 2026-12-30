//! 个人工作台只订阅本终端发起的一轮对话。浏览器和终端共享完成记录，草稿和流式预览各自保存。
//! 预览可能被截断、重试或撤销。最终内容由工作台同步，不能把预览当作已完成的答复写入历史。
use super::*;
use crate::agent_tui::desk::Conversation;
use kiana_session::AgentSessionEvent;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Preview {
    conversation: Conversation,
    stage: String,
    changed: bool,
    last_activity: Option<Instant>,
    closeout_notice: Option<String>,
}

impl Preview {
    fn update(&mut self, event: &AgentSessionEvent) {
        self.conversation.push(event);
        self.last_activity = Some(Instant::now());
        match event {
            AgentSessionEvent::MessageStart { message } if message.role() == "assistant" => {
                self.stage.clear();
            }
            AgentSessionEvent::MessageUpdate { .. } => self.stage.clear(),
            AgentSessionEvent::ToolExecutionStart { .. } => self.stage = "正在使用工具".into(),
            AgentSessionEvent::CompactionStart { .. } => self.stage = "正在整理上下文".into(),
            AgentSessionEvent::AutoRetryStart {
                attempt,
                delay_ms,
                error_message,
                ..
            } => {
                self.stage =
                    kiana_core::provider_diagnostic::retry(error_message, *attempt, *delay_ms);
            }
            AgentSessionEvent::FallbackModelSwitched { warning, .. } => {
                self.stage = warning.clone();
            }
            AgentSessionEvent::HookNotification {
                hook_event,
                message,
                ..
            } if hook_event == "background_closeout" => {
                self.closeout_notice = Some(message.clone());
            }
            _ => {}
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
    #[cfg(test)]
    pub(super) fn pending_for_test() -> Self {
        Self {
            job: tokio::task::spawn_local(std::future::pending()),
            _listener: Subscription(Box::new(|| {})),
            preview: Arc::new(Mutex::new(Preview::default())),
            started: Instant::now(),
            second: 0,
        }
    }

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
        let label = format!("{stage}  {}s", self.started.elapsed().as_secs());
        let idle = lock
            .last_activity
            .unwrap_or(self.started)
            .elapsed()
            .as_secs();
        if idle >= 20 {
            format!("{label}  已经 20 秒没有新内容，可继续等，或按 Esc 停止后重试、换模型")
        } else {
            label
        }
    }

    pub(super) fn with_live<T>(&self, paint: impl FnOnce(&mut Conversation) -> T) -> T {
        let mut guard = self.preview.lock().unwrap_or_else(|e| e.into_inner());
        paint(&mut guard.conversation)
    }
}

impl Ui {
    pub(super) async fn tasks_command(&mut self, cmd: &str, args: &str) -> Result<()> {
        if cmd != "tasks" || !(args == "closeout" || args.starts_with("closeout ")) {
            self.root(Page::Tasks);
            return Ok(());
        }
        let command = format!("/tasks {args}");
        let text = kiana_session::panel_commands::execute_headless(&self.session, &command)
            .await
            .ok_or("没有这条指令。")??;
        self.go(Page::Document("后台任务收尾".into(), text));
        Ok(())
    }
    /// 仅在本人按发送键时检查，排队重放和自动发送不走这个入口。
    pub(super) fn submit_typed_agenda(
        &mut self,
        input: &str,
        confirmed: Option<&kiana_session::personal_home::AgendaPreview>,
    ) -> Result<bool> {
        use kiana_session::personal_home::AgendaSubmission;
        if self.page == Page::Home
            && !self.queue.is_editing()
            && input.len() <= 16_384
            && self.pending.is_none()
            && !self.client.busy()
            && self
                .drafts
                .get(&self.draft_key())
                .is_some_and(|draft| draft.directly_typed() && draft.text.trim() == input)
            && let Some(owner) = self.reminders.owner.as_deref()
            && let Some(result) = self
                .session
                .submit_typed_agenda(owner, input, confirmed)
                .map_err(|e| e.to_string())?
        {
            match result {
                AgendaSubmission::Confirm(preview) => self.form = Some(Form::agenda(preview)),
                AgendaSubmission::Saved(receipt) => {
                    self.clear_home_draft();
                    self.after_work_operation("agenda");
                    self.go(Page::Document("个人安排".into(), receipt));
                }
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn send_home(&mut self, text: &str, addressed: bool, queue: bool) -> Result<()> {
        // Match AgentSession::prompt_at_desk before reserving a turn or discarding the draft.
        if text.len() > 16_384 {
            self.draft().unfold_all();
            return Err("管家单条消息限 16 KiB，请分段发送。草稿已保留。".into());
        }
        if text.starts_with(['/', ':', '!']) {
            return Err("管家只接收普通文字。请按 Ctrl+P 查看工作台命令。".into());
        }
        if queue {
            if self.page != Page::Home || addressed {
                return Err("请在管家首页排队普通文字，草稿已保留。".into());
            }
            self.queue.push(&self.session, text)?;
            return Ok(());
        }
        if self.pending.is_some() {
            if self.page != Page::Home || addressed {
                return Err("管家正在回复，草稿已保留。回到首页可以排队。".into());
            }
            {
                let turn = self.pending.as_ref().ok_or("当前对话已结束。")?;
                if turn.job.is_finished() {
                    return Err("本轮已经结束，请再按 Enter 发送。".into());
                }
                self.client.steer_terminal(self.chat_revision, text)?;
                turn.with_live(|turn| turn.steer(text));
                self.sync_chat();
                self.message = "已追加到本轮".into();
            }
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
        let preview = Arc::new(Mutex::new(Preview {
            conversation: Conversation::start(&self.session, text, self.locale),
            ..Preview::default()
        }));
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
        let settled = self.client.finish_terminal(outcome);
        let closeout_notice = reply
            .preview
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .closeout_notice
            .take();
        if settled.is_ok()
            && let Some(at) = self.client.message_times().last().copied()
            && let Some((question, answer)) = self.client.snapshot().0.last()
        {
            let mut turn = {
                let mut guard = reply.preview.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut guard.conversation)
            };
            turn.finish(answer);
            self.reader.record(at, question, turn);
        }
        match settled {
            Ok(Some(missed)) => {
                self.queue.pause();
                self.retry = Some(missed);
                self.message = "本轮已结束，追加内容未发送。按 Ctrl+R 取回。".into();
            }
            Ok(None) => {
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
        if let Some(notice) = closeout_notice {
            self.go(Page::Document("后台任务收尾".into(), notice));
        }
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
        if self.page == Page::Home {
            let key = self.draft_for(&Page::Home);
            let cleared = self.drafts.get(&key).is_none_or(|e| e.was_cleared());
            self.queue.sync_edit(cleared);
        }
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::terminal_ui::composer::{self, Action};

    #[test]
    fn closeout_notice_is_retained_for_the_work_user() {
        let mut preview = Preview::default();
        preview.update(&AgentSessionEvent::HookNotification {
            message: "后台任务仍可能产生费用".into(),
            level: "info".into(),
            hook_event: "background_closeout".into(),
        });
        assert_eq!(
            preview.closeout_notice.as_deref(),
            Some("后台任务仍可能产生费用")
        );
    }

    fn queue(items: &[&str]) -> Queue {
        let mut queue = Queue::default();
        for item in items {
            queue.push_for_test("s", item).unwrap();
        }
        queue
    }

    fn last_id(queue: &Queue) -> usize {
        match queue.last() {
            Some(Action::Take(id)) => id,
            _ => panic!("last item should be takeable"),
        }
    }

    #[test]
    fn work_edit_save_replaces_in_place_and_blocks_old_a_and_b() {
        let mut queue = queue(&["A", "B"]);
        queue.take(1).unwrap();
        assert_eq!(queue.next_for_test("s").unwrap(), None);
        queue.push_for_test("s", "A2").unwrap();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("A2"));
        queue.sent();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("B"));
        queue.sent();
        assert_eq!(queue.next_for_test("s").unwrap(), None);
    }

    #[test]
    fn work_edit_cancel_restores_a_and_explicit_delete_skips_a() {
        let mut queue = queue(&["A", "B"]);
        queue.take(1).unwrap();
        let cleared = Editor::default();
        assert!(!composer::enter_edit(&mut queue, Some(&cleared), false));
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("A"));
        queue.sent();
        let second = last_id(&queue);
        queue.take(second).unwrap();
        let blank = Editor::new("");
        assert!(composer::enter_edit(&mut queue, Some(&blank), false));
        queue.delete_edit();
        assert_eq!(queue.next_for_test("s").unwrap(), None);
    }

    #[test]
    fn work_taking_last_keeps_earlier_task_running_and_manual_pause() {
        let mut queue = queue(&["A", "B", "C"]);
        let last = last_id(&queue);
        queue.take(last).unwrap();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("A"));
        queue.sent();
        queue.toggle().unwrap();
        queue.push_for_test("s", "C2").unwrap();
        assert_eq!(queue.next_for_test("s").unwrap(), None);
        queue.toggle().unwrap();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("B"));
        queue.sent();
        assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("C2"));
    }
    pub(in crate::app::work_tui) async fn desk_ui(dir: &std::path::Path) -> Ui {
        use kiana_config::settings::SettingsManager;
        use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
        use kiana_session::workspace_home::{self, WorkspaceHome};
        let root = workspace_home::root(dir, None);
        let desk = kiana_session::personal_home::prepare_desk(&root).unwrap();
        let home = WorkspaceHome::prepare(&root, &desk).unwrap();
        let cwd = desk.to_string_lossy().into_owned();
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.clone()),
            agent_dir: Some(dir.join("agent").to_string_lossy().into_owned()),
            settings_manager: Some(SettingsManager::in_memory(Default::default())),
            session_manager: Some(home.open(&cwd).unwrap()),
            no_tools: Some(NoTools::All),
            memory_enabled_override: Some(false),
            skip_default_model_discovery: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        session.work_engine().open_pm_home().unwrap();
        assert!(session.on_pm_home());
        Ui::new(session, projects::Local::new(None)).unwrap()
    }

    mod agenda;

    #[tokio::test(flavor = "current_thread")]
    async fn enter_saves_recalled_item_through_work_keys() {
        let dir = tempfile::tempdir().unwrap();
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut ui = desk_ui(dir.path()).await;
                let session = ui.session.clone();
                ui.queue.push(&session, "A").unwrap();
                ui.queue.push(&session, "B").unwrap();
                ui.compose_action(Action::Take(1)).unwrap();
                *ui.draft() = Editor::new("/bad");
                assert!(ui.key("\r").await.is_err());
                assert_eq!(ui.draft().text, "/bad");
                assert_eq!(ui.queue.next(&session).unwrap(), None);
                *ui.draft() = Editor::new("A2");
                assert_eq!(ui.queue.next(&session).unwrap(), None);
                ui.queue.toggle().unwrap();
                let original_plan = session.plan_state();
                let mut changed_plan = original_plan.clone();
                changed_plan.plan_mode = !changed_plan.plan_mode;
                session.set_plan_state(changed_plan);
                assert!(ui.key("\r").await.is_err());
                assert_eq!(ui.draft().text, "A2");
                session.set_plan_state(original_plan);
                ui.key("\r").await.unwrap();
                assert!(ui.draft().text.is_empty());
                assert_eq!(ui.queue.next(&session).unwrap(), None);
                ui.queue.toggle().unwrap();
                assert_eq!(ui.queue.next(&session).unwrap().as_deref(), Some("A2"));
                ui.queue.sent();
                assert_eq!(ui.queue.next(&session).unwrap().as_deref(), Some("B"));
                session.dispose();
            })
            .await;
    }
}
