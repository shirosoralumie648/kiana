//! Input dispatch keeps pending confirmations separate from typed text.
use super::dialog::{DraftRoute, draft_typing_key, type_draft_key};
use super::*;
use crate::terminal_ui::mouse::{self, Input};
use crate::terminal_ui::shortcuts::{self, Action as Chat};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Confirmation {
    Quit,
    Rewind,
}

impl Confirmation {
    fn hint(self) -> &'static str {
        match self {
            Self::Quit => "再按一次 Ctrl+C 退出",
            Self::Rewind => "再按一次 Esc 选择回退点",
        }
    }
}

pub(super) struct PendingKey {
    action: Confirmation,
    at: Instant,
}

impl PendingKey {
    fn matches(&self, action: Confirmation) -> bool {
        self.action == action && self.at.elapsed() < Duration::from_secs(2)
    }

    pub(super) fn deadline(&self) -> Instant {
        self.at + Duration::from_secs(2)
    }
}

impl Ui {
    fn confirm_key(&mut self, action: Confirmation) {
        self.pending_key = Some(PendingKey {
            action,
            at: Instant::now(),
        });
        self.notice = action.hint().into();
    }

    pub(super) fn expire_key(&mut self) -> bool {
        if let Some(press) = &self.pending_key
            && !press.matches(press.action)
        {
            if self.notice == press.action.hint() {
                self.notice.clear();
            }
            self.pending_key = None;
            return true;
        }
        false
    }

    fn recall(&mut self, up: bool) {
        if self.history.is_empty() {
            return;
        }
        let (i, saved) = self
            .recalled
            .take()
            .unwrap_or_else(|| (self.history.len(), self.draft.clone()));
        let i = if up { i.saturating_sub(1) } else { i + 1 };
        if let Some(item) = self.history.get(i) {
            self.draft = saved.clone();
            self.draft.recall(item);
            self.recalled = Some((i, saved));
        } else {
            self.draft = saved
        }
    }

    fn cancel_or_quit(&mut self, ctrl_c: bool, previous: Option<PendingKey>) {
        if ctrl_c
            && self.draft.text.is_empty()
            && self.images.is_empty()
            && self.rejected_steering.pop_back().is_some()
        {
            self.notice = "已放弃一条被拒绝的追加。".into();
        } else if !ctrl_c && self.events.active() {
            self.queue.pause();
            self.after_abort = None;
            self.interrupt();
            self.notice = "正在停止…".into();
        } else if !ctrl_c && self.scroll != 0 {
            self.scroll = 0
        } else if ctrl_c {
            if self.draft.text.is_empty() && self.images.is_empty() {
                if previous.is_some_and(|press| press.matches(Confirmation::Quit)) {
                    if self.exit_unfinished() {
                        self.exit = Some(Exit::Quit);
                    } else {
                        self.request_exit();
                    }
                } else {
                    self.confirm_key(Confirmation::Quit);
                }
            } else {
                self.draft = Editor::default();
                self.images.clear();
                self.reclaim_paths = false;
                self.recovered_steer = false;
                self.recalled = None
            }
        }
    }

    fn can_pick_rewind(&self) -> bool {
        self.local_project
            && !self.work
            && !self.bash.mode
            && self.bash.running.is_none()
            && self.draft.text.is_empty()
            && self.images.is_empty()
            && !self.events.active()
            && self.scroll == 0
    }

    async fn rewind_press(
        &mut self,
        rpc: &mut Rpc,
        previous: Option<PendingKey>,
    ) -> Result<(), String> {
        if previous.is_some_and(|press| press.matches(Confirmation::Rewind)) {
            return self.rewind_menu(rpc, false).await;
        }
        self.confirm_key(Confirmation::Rewind);
        Ok(())
    }

    pub(super) fn move_or_recall(&mut self, up: bool) -> Result<(), String> {
        if self.originals.recall.has_data()
            && self.recalled.is_none()
            && self.draft.move_row(up, self.wrap)
        {
            return Ok(());
        }
        if self.recall_rewound(up) {
            return Ok(());
        }
        if up && !self.rejected_steering.is_empty() {
            if !self.draft.text.is_empty() || !self.images.is_empty() || self.draft.rejected {
                return Err("已有草稿，请先发送、暂存或清空，再按 ↑ 取回被拒绝的追加。".into());
            }
            let item = self
                .rejected_steering
                .pop_back()
                .expect("checked rejected draft");
            self.draft = Editor::new(item.text);
            self.images = item.images;
            self.reclaim_paths = item.path_images;
            self.recovered_steer = true;
            self.recalled = None;
            self.notice = if self.reclaim_paths {
                "原消息含路径图片，请移除 @ 路径并重新附图。".into()
            } else {
                "已取回被拒绝的追加；请检查后自行发送。".into()
            };
            return Ok(());
        }
        if up
            && self.draft.text.is_empty()
            && let Some(item) = self.queue.last()
        {
            return self.compose_action(item);
        }
        if self.recalled.is_some() || !self.draft.move_row(up, self.wrap) {
            self.recall(up)
        }
        Ok(())
    }

    async fn dialog_key(&mut self, rpc: &mut Rpc, key: &str, rows: usize) -> Result<(), String> {
        let Some(dialog) = self.dialogs.front_mut() else {
            return Ok(());
        };
        let now = Instant::now();
        let answer = match dialog.deferred_route(key, self.last_typed, now) {
            DraftRoute::Card => dialog.key_at(key, rows, now),
            DraftRoute::Engage => {
                dialog.engage(now);
                dialog.note_draft(&self.draft.text);
                None
            }
            DraftRoute::Draft => {
                type_draft_key(&mut self.draft, key);
                self.last_typed = Some(now);
                dialog.note_draft(&self.draft.text);
                None
            }
            DraftRoute::Swallow => {
                dialog.note_draft(&self.draft.text);
                None
            }
        };
        if let Some(answer) = answer {
            let cancelled = answer["error"]["message"] == "cancelled";
            let declined = answer["result"]["decision"] == "decline";
            if dialog.is_approval() && (cancelled || declined) {
                self.background.disable();
                if cancelled
                    && self.events.active()
                    && self.background.owns_turn(self.events.turn_id())
                {
                    self.session.request_abort();
                }
                if declined
                    && answer["result"]["reason"]
                        .as_str()
                        .is_none_or(|reason| reason.trim().is_empty())
                    && !self.session.continue_after_reject()
                {
                    self.stopped_by_reject = true;
                }
            }
            self.dialogs.pop_front();
            if let Some(reply) = self.events.answer(&answer) {
                rpc.send(&reply).await.map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub(super) async fn key(
        &mut self,
        rpc: &mut Rpc,
        key: &str,
        rows: usize,
    ) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        let previous = self.pending_key.take();
        if self.exit_prompt.is_some() {
            return self.exit_prompt_key(rpc, key).await;
        }
        if is("ctrl+d") && !self.dialogs.is_empty() {
            self.request_exit();
            return Ok(());
        }
        if self.dialogs.front().is_some() {
            return self.dialog_key(rpc, key, rows).await;
        }
        if let Some(help) = &mut self.help {
            if help.key(key) {
                self.help = None;
            }
            return Ok(());
        }
        if self.compaction.is_some() {
            if is("escape") || is("ctrl+c") {
                self.stop_compaction();
            }
            return Ok(());
        }
        if self.stale_cache.is_some() && self.stale_cache_key(rpc, key).await? {
            return Ok(());
        }
        self.notice.clear();
        if self.nav.link.as_ref().is_some_and(|link| link.confirm(key)) {
            return Ok(());
        }
        if self.image_prompt.is_some() {
            return self.image_decision(key).await;
        }
        if self.ultra.visible() {
            Box::pin(self.ultra.key(key)).await;
            return Ok(());
        }
        if self.upstream.is_some() {
            Box::pin(self.upstream_input(key)).await;
            return Ok(());
        }
        if self.init.is_some() {
            return self.init_key(rpc, key).await;
        }
        if self.setup_github.is_some() {
            return self.setup_github_key(rpc, key).await;
        }
        if self.model_quote_pending() {
            return self.model_quote_key(key).await;
        }
        if self.diff.is_some() && self.picker != Some(Picker::Files) {
            if is("enter") {
                return self.diff_preview(None).await;
            }
            self.diff_key(key);
            return Ok(());
        }
        if self.plan_editor.is_some() {
            return self.edit_key(key);
        }
        if self.picker.is_none() && self.transcript_key(key).await? {
            return Ok(());
        }
        if self.side.is_open() {
            return self.side.key(rpc, key).await;
        }
        if (is("enter") || is("tab")) && self.submission_rejected() {
            return Err(Editor::TOO_LONG.into());
        }
        if self.picker.is_some() {
            return Box::pin(self.picker_key(rpc, key)).await;
        }
        if self.paste_key(key).await? {
            return Ok(());
        }
        if draft_typing_key(key) {
            self.last_typed = Some(Instant::now());
            self.session.prewarm_background_transport();
        }
        self.composer_key(rpc, key, rows, previous).await
    }

    fn submission_rejected(&self) -> bool {
        if self.picker.is_some() {
            self.query.rejected
        } else {
            self.draft.rejected
        }
    }

    async fn composer_key(
        &mut self,
        rpc: &mut Rpc,
        key: &str,
        rows: usize,
        previous: Option<PendingKey>,
    ) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        if self
            .extension_keys
            .dispatch(&self.session, key)
            .await
            .is_some()
        {
            return Ok(());
        }
        let action = shortcuts::resolve(key);
        if !self.work && action == Some(Chat::Permissions) {
            return self.cycle_permission();
        }
        if self.bash.mode {
            if self.path_key(key, rows) {
                return Ok(());
            }
            return self.bash_key(rpc, key, rows, previous).await;
        }
        if self.bash.running.is_some()
            && (action == Some(Chat::Cancel)
                || action == Some(Chat::ClearOrQuit)
                    && self.draft.text.is_empty()
                    && self.images.is_empty())
        {
            return self.abort_bash(rpc).await;
        }
        if is("enter")
            && self.retry.ready
            && !self.events.active()
            && self.images.is_empty()
            && self.draft.text.is_empty()
        {
            return self.retry_turn(rpc).await;
        }
        if is("enter")
            && self.goal_awaiting_confirmation()
            && !self.events.active()
            && self.images.is_empty()
            && self.draft.text.is_empty()
        {
            return self.resume_goal(rpc).await;
        }
        if self.path_key(key, rows) {
            return Ok(());
        }
        if action == Some(Chat::Cancel) && self.can_pick_rewind() {
            return self.rewind_press(rpc, previous).await;
        } else if matches!(action, Some(Chat::ClearOrQuit | Chat::Cancel)) {
            self.cancel_or_quit(action == Some(Chat::ClearOrQuit), previous);
        } else if is("ctrl+d") && self.draft.text.is_empty() {
            self.request_exit()
        } else if is("f1") || (key == "?" && self.draft.text.is_empty()) {
            self.show_help();
        } else if action == Some(Chat::Commands) || (self.draft.text.is_empty() && key == "/") {
            self.pick(Picker::Actions);
        } else if !self.work && self.draft.text.is_empty() && key == "!" {
            self.enter_bash();
        } else if self.local_project && is("ctrl+t") {
            return self.start_files().await;
        } else if action == Some(Chat::CompleteOrQueue) && self.draft.reference().is_some() {
            // Completion can still be indexing this path.
            self.notice = "等待路径建议，Ctrl+T 浏览文件。".into();
        } else if action == Some(Chat::CompleteOrQueue) && self.events.active() {
            return self.enqueue();
        } else if self.local_project
            && !self.work
            && !self.events.active()
            && self.ultra_keys.iter().any(|binding| is(binding))
        {
            self.toggle_ultra()?;
        } else if action == Some(Chat::Pause) {
            return self.compose_action(ComposeAction::Toggle);
        } else if action == Some(Chat::Stash) {
            return self.compose_action(ComposeAction::Swap);
        } else if !self.work && is("ctrl+n") {
            return Box::pin(self.switch_to(rpc, None)).await;
        } else if !self.work && action == Some(Chat::Conversations) {
            return self.session_picker(Picker::Sessions, "");
        } else if action == Some(Chat::History) {
            self.pick(Picker::History)
        } else if action == Some(Chat::ToggleTools) {
            self.notice = self.feed.toggle_all();
        } else if is("alt+o") {
            if let Some(id) = self.feed.latest_tool() {
                self.feed.toggle_tool(id, 0)
            } else {
                self.notice = "还没有工具输出。".into();
            }
        } else if is("pageUp") {
            self.scroll = self.scroll.saturating_add(self.page)
        } else if is("pageDown") {
            self.scroll = self.scroll.saturating_sub(self.page)
        } else if is("up") || is("down") {
            return self.move_or_recall(is("up"));
        } else if action == Some(Chat::Send) {
            return Box::pin(self.submit(rpc)).await;
        } else {
            self.recalled = None;
            self.draft.key(key)
        }
        Ok(())
    }
}

pub(super) struct InputBatch {
    pub(super) keys: Vec<Input>,
    pub(super) stale: bool,
    pub(super) dirty: bool,
    pub(super) changed: Option<Hits<Target>>,
    pub(super) was_open: bool,
    pub(super) rows: usize,
}

impl Ui {
    pub(super) async fn handle_inputs(
        &mut self,
        screen: &mut Screen,
        rpc: &mut Rpc,
        batch: InputBatch,
    ) -> bool {
        let InputBatch {
            keys,
            mut stale,
            mut dirty,
            changed,
            was_open,
            rows,
        } = batch;
        for input in keys {
            if self.exit_prompt.is_some() {
                match &input {
                    Input::Key(k) => {
                        stale = true;
                        if let Err(error) = Box::pin(self.exit_prompt_key(rpc, k)).await {
                            self.notice = error;
                        }
                        dirty = true;
                    }
                    Input::Pointer(p) if p.gesture == mouse::Gesture::Click => {
                        let target = self.hits.target(*p).map(|(target, _)| *target);
                        if let Some(target) = target {
                            stale = true;
                            if let Err(error) =
                                Box::pin(self.pointer(rpc, target, 0, p.gesture, rows)).await
                            {
                                self.notice = error;
                            }
                            dirty = true;
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if was_open && !self.approvals.active() {
                break;
            }
            if self.approvals.active()
                && let Input::Key(k) = &input
                && matches_key(k, "ctrl+d")
            {
                self.request_exit();
                dirty = true;
                continue;
            }
            if self.approvals.active() {
                self.approvals
                    .input(input, stale || dirty, &mut self.notice)
                    .await;
                dirty = true;
                if !self.approvals.active() {
                    break;
                }
                continue;
            }
            if !matches!(&input, Input::Key(_)) {
                self.pending_key = None;
            }
            let modal = self.dialogs.front().map(|d| d.id.clone());
            let result = match input {
                Input::Pointer(p) => {
                    if let Some(help) = &mut self.help {
                        help.wheel(p.gesture);
                        dirty = true;
                        continue;
                    }
                    // A wheel movement can change the decision under Enter.
                    // Show the new selection before accepting a click.
                    if self.image_prompt.is_some()
                        || stale
                        || p.gesture == mouse::Gesture::Click
                            && (dirty
                                || changed
                                    .as_ref()
                                    .is_some_and(|old| !pointer::stable(old, &self.hits, p)))
                    {
                        continue;
                    }
                    let Some((target, x)) = self.hits.target(p) else {
                        continue;
                    };
                    let target = *target;
                    stale = p.gesture == mouse::Gesture::Click;
                    if let Target::Key("\x1c") = target {
                        self.notice = screen.select_text();
                        Ok(())
                    } else {
                        Box::pin(self.pointer(rpc, target, x, p.gesture, rows)).await
                    }
                }
                Input::Key(k) => {
                    stale = true;
                    Box::pin(self.follower_key(rpc, &k, rows)).await
                }
                Input::Capture(on) => {
                    stale = true;
                    self.notice = mouse::notice(on).into();
                    Ok(())
                }
            };
            if let Err(error) = result {
                self.notice = error
            }
            dirty = true;
            if !screen.active()
                || self.exit.is_some()
                || modal.is_some() && modal.as_ref() != self.dialogs.front().map(|d| &d.id)
            {
                break;
            }
        }
        dirty
    }
}
