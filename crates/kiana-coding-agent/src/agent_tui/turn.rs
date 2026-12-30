//! Messages and ordered responses on the in-process session channel.
use super::*;

#[derive(Default)]
pub(super) struct Retry {
    request: Option<Value>,
    pub(super) ready: bool,
}

impl Retry {
    // A truncated answer ends the turn as failed to pause queued work. There is
    // nothing to fix in authentication, and empty Enter must not replay the prompt.
    fn settle(&mut self, turn: &Value, explicit_retry: bool) -> bool {
        let request_failed = turn["status"] == "failed"
            && !turn["error"]["message"]
                .as_str()
                .is_some_and(crate::terminal_ui::events::is_output_limit);
        self.ready = self.request.is_some() && (request_failed || explicit_retry);
        if !self.ready && !explicit_retry {
            self.request = None;
        }
        request_failed
    }
}

pub(super) struct SteerDraft {
    pub(super) text: String,
    pub(super) images: Vec<Value>,
    pub(super) path_images: bool,
}

// Limits cover encoded image payload retained across all scopes; the editor
// separately bounds each text draft.
const MAX_STEER_SNAPSHOTS: usize = 32;
const MAX_STEER_BYTES: usize = 96 * 1024 * 1024;

pub(super) fn snapshot_bytes(images: &[Value]) -> usize {
    images.iter().fold(0usize, |size, image| {
        size.saturating_add(image["data"].as_str().map_or(0, str::len))
    })
}

pub(super) fn fits_steer_budget(count: usize, bytes: usize, next: usize) -> bool {
    count < MAX_STEER_SNAPSHOTS && bytes.saturating_add(next) <= MAX_STEER_BYTES
}

impl SteerDraft {
    pub(super) fn bytes(&self) -> usize {
        snapshot_bytes(&self.images)
    }
}

fn attachment_notice(missing: &[String], skipped: &[String]) -> Option<String> {
    let mut notes = Vec::new();
    if !missing.is_empty() {
        notes.push(format!("没找到 {}，已按原文发送。", missing.join("、")));
    }
    if !skipped.is_empty() {
        notes.push(format!("没附上 {}。", skipped.join("、")));
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

impl Ui {
    pub(super) fn steer_budget_available(&self, images: &[Value], extra: usize) -> bool {
        let (saved_count, saved_bytes) = self.sessions.steer_usage();
        let (held_count, held_bytes) = self.originals.recall.steer_usage();
        let saved_bytes = saved_bytes.saturating_add(held_bytes);
        let count = saved_count
            .saturating_add(held_count)
            .saturating_add(self.steering.len())
            .saturating_add(self.rejected_steering.len());
        let bytes = self
            .steering
            .values()
            .chain(self.rejected_steering.iter())
            .fold(saved_bytes, |sum, draft| sum.saturating_add(draft.bytes()));
        fits_steer_budget(count, bytes, snapshot_bytes(images).saturating_add(extra))
    }

    fn background_notice_seen(&mut self, packet: &Value) -> bool {
        if packet["type"] != "hook_notification" || packet["hookEvent"] != "background_model" {
            return true;
        }
        self.session.acknowledge_background_model_notice();
        !std::mem::replace(&mut self.background_notice_shown, true)
    }

    pub(super) async fn retry_turn(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        self.ensure_writable()?;
        self.idle()?;
        let request = self.retry.request.as_mut().ok_or("没有可重试的消息。")?;
        let id = Uuid::new_v4().to_string();
        request["id"] = json!(id);
        rpc.send(request).await.map_err(|e| e.to_string())?;
        self.retry.ready = false;
        self.stopped_by_reject = false;
        self.events.start(&self.session.session_id(), &id);
        self.started = Instant::now();
        self.notifier.start();
        self.progress = Default::default();
        self.idle.touch(Instant::now());
        self.after_abort = None;
        self.feed.note(false, "已重试上一条消息");
        Ok(())
    }

    /// 设置里选了“命令结束后让模型继续”时，直接让模型处理刚记进对话的结果。
    async fn follow_up(&mut self, rpc: &mut Rpc, command: &str) -> Result<(), String> {
        self.ensure_writable()?;
        self.idle()?;
        if readonly_commands::selected_model_id(&self.session).is_none() {
            return Err("命令已完成。尚未选择对话模型，用 /model 选择后再让模型继续。".into());
        }
        if self.approval.is_some() {
            return Err("请先完成计划确认。".into());
        }
        let id = Uuid::new_v4().to_string();
        let message = format!(
            "继续处理刚才运行的命令 `{}` 的结果。",
            feed::one_line(command)
        );
        let request = json!({"type":"prompt","id":id,"message":message.clone(),"images":[]});
        rpc.send(&request).await.map_err(|e| e.to_string())?;
        self.retry = Retry {
            request: Some(request),
            ready: false,
        };
        self.events.start(&self.session.session_id(), &id);
        self.started = Instant::now();
        self.notifier.start();
        self.progress = Default::default();
        self.idle.touch(Instant::now());
        self.after_abort = None;
        self.interruption = None;
        self.feed.user(message);
        self.feed.note(false, "命令已结束，已让模型继续处理");
        Ok(())
    }

    async fn finish_bash(&mut self, rpc: &mut Rpc, packet: &Value) {
        let Some(run) = self.bash.running.take() else {
            return;
        };
        if packet["id"].as_str() != Some(run.id.as_str()) {
            self.bash.running = Some(run);
            return;
        }
        if packet["success"] == false {
            let error = packet["error"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("命令运行失败")
                .to_owned();
            self.feed.bash_failed(run.row, error);
            return;
        }
        let data = &packet["data"];
        self.feed.bash_done(run.row, data);
        let cancelled = data["cancelled"].as_bool().unwrap_or(false);
        if self.bash.follow_up
            && !cancelled
            && let Err(error) = self.follow_up(rpc, &run.command).await
        {
            self.feed.note(true, error);
        }
    }

    fn bash_update(&mut self, packet: &Value) -> bool {
        if packet["type"] != "bash_execution_update" {
            return false;
        }
        let matching =
            self.bash.running.as_ref().and_then(|run| {
                (packet["id"].as_str() == Some(run.id.as_str())).then_some(run.row)
            });
        if let Some(row) = matching {
            self.feed
                .bash_delta(row, packet["delta"].as_str().unwrap_or_default());
        }
        true
    }

    async fn bash_response(&mut self, rpc: &mut Rpc, packet: &Value) -> bool {
        match packet["command"].as_str() {
            Some("bash") => {
                self.finish_bash(rpc, packet).await;
                true
            }
            Some("abort_bash") => true,
            _ => false,
        }
    }

    fn prompt_images(&self, extension: bool, paths: &[Value]) -> Result<Vec<Value>, String> {
        files::check_images(
            extension,
            self.images.len(),
            paths.len(),
            files::accepts_images(&self.session),
        )?;
        Ok(if extension {
            Vec::new()
        } else {
            self.images
                .iter()
                .cloned()
                .chain(paths.iter().cloned())
                .collect()
        })
    }

    pub(super) async fn send(&mut self, rpc: &mut Rpc, text: &str) -> Result<(), String> {
        self.send_prompt(rpc, text, false).await
    }

    fn allow_text_continuation(&self, id: &str, text: &str) {
        if self.local_project
            && !self.work
            && !self.session.is_work_session()
            && self.session.active_work().is_none()
            && !self.session.on_pm_home()
            && !self.session.goal_state().is_live()
            && self.session.structured_output_schema().is_none()
            && self
                .session
                .model()
                .is_some_and(|model| !kiana_session_core::virtual_models::is_virtual_model(&model))
        {
            let settings = self.session.settings_manager();
            let retry = settings.get_retry_settings();
            if retry.enabled && retry.max_retries >= 1.0 {
                self.session
                    .agent()
                    .allow_text_continuation(id, text, move || {
                        let retry = settings.get_retry_settings();
                        retry.enabled && retry.max_retries >= 1.0
                    });
            }
        }
    }

    fn check_prompt(&self, text: &str) -> Result<Option<bool>, String> {
        self.ensure_writable()?;
        if self.bash.running.is_some() {
            return Err("命令仍在运行，请等它结束或按 Esc 停止。".into());
        }
        if text.trim().is_empty() && self.images.is_empty() {
            return Ok(None);
        }
        // The session resolves registered extension commands before model
        // preflight. A local command takes text only. Keep queued images for
        // the next conversation request, just like built-in panels do.
        let extension = text.strip_prefix('/').is_some_and(|s| {
            let name = s.split_once(' ').map_or(s, |(name, _)| name);
            self.session.extension_runner().get_command(name).is_some()
        });
        if !extension && readonly_commands::selected_model_id(&self.session).is_none() {
            return Err(kiana_config::models::resolver::model_selection_hint(
                &self.session.model_runtime().get_available_snapshot(),
            )
            .unwrap_or_else(|| {
                "尚未选择对话模型。用 /model 查看可用模型，/runtime 核对配置。".into()
            }));
        }
        if self.approval.is_some() {
            return Err("请先完成计划确认。".into());
        }
        self.check_reclaimed_images(text)?;
        Ok(Some(extension))
    }

    pub(super) async fn send_prompt(
        &mut self,
        rpc: &mut Rpc,
        text: &str,
        from_composer: bool,
    ) -> Result<(), String> {
        let Some(extension) = self.check_prompt(text)? else {
            return Ok(());
        };
        let busy = self.events.active();
        let id = Uuid::new_v4().to_string();
        let direct_images = if extension { &[][..] } else { &self.images };
        if busy && !self.steer_budget_available(direct_images, 0) {
            return Err("追加恢复空间已满，当前草稿已保留。请先取回或放弃被拒绝的追加；未收到回执的请求需等待回执。".into());
        }
        // A turn can settle between the last painted delta and dispatch.
        // Let the host start a normal prompt if it is already idle when it
        // receives the request. An unconditional steer would wait forever.
        let attached = if extension {
            files::Attached::text_only(text.to_owned())
        } else {
            self.expand_references(text).await?
        };
        let images = self.prompt_images(extension, &attached.images)?;
        let message = attached.text;
        let mut request = json!({"type":"prompt","id":id,"message":message,"images":images});
        if busy {
            request["streamingBehavior"] = json!("steer");
        } else if from_composer && images.is_empty() && !text.trim_start().starts_with('/') {
            self.allow_text_continuation(&id, &message);
        }
        let original =
            (!busy && !extension).then_some((text, message.as_str(), attached.images.as_slice()));
        self.send_recorded(rpc, &request, original).await?;
        self.idle.touch(Instant::now());
        self.after_abort = None;
        if busy {
            self.steering.insert(
                id,
                SteerDraft {
                    text: text.to_owned(),
                    images: if extension {
                        Vec::new()
                    } else {
                        self.images.clone()
                    },
                    path_images: !attached.images.is_empty(),
                },
            );
            self.feed.note(
                false,
                "追加请求等待回执；未收到回执时状态未知，不会自动重发。",
            );
        } else {
            self.retry = Retry {
                request: (!extension).then_some(request),
                ready: false,
            };
            self.stopped_by_reject = false;
            self.events.start(&self.session.session_id(), &id);
            self.started = Instant::now();
            self.notifier.start();
            self.progress = Default::default();
        }
        self.reclaim_paths = false;
        self.recovered_steer = false;
        if !extension {
            self.interruption = None;
            self.references.retain(|r| !r.included(text));
            if let Some(notice) = attachment_notice(&attached.missing, &attached.skipped) {
                self.notice = notice;
            }
        }
        let mut label = text.to_owned();
        if !images.is_empty() {
            label.push_str(&format!("   [图片 × {}]", images.len()));
            self.images.clear();
        }
        if busy {
            self.feed.steer(label);
        } else {
            self.feed.user(label);
        }
        if !text.trim().is_empty() && self.history.last().map(String::as_str) != Some(text) {
            self.history.push(text.to_owned());
        }
        Ok(())
    }

    pub(super) async fn receive(&mut self, rpc: &mut Rpc, packet: Value) -> io::Result<()> {
        if self.side.receive(rpc, &packet).await || self.bash_update(&packet) {
            return Ok(());
        }
        self.compaction_event(&packet);
        if self.feed.extension_update(&packet) {
            return Ok(());
        }
        if !self.background_event(&packet) && self.background_notice_seen(&packet) {
            let _ = self.feed.hook_notification(&packet);
        }
        let _ = self.feed.fallback_switched(&packet);
        if self.events.active() && packet["type"] != "response" {
            self.idle.touch(Instant::now());
        }
        if packet["type"] == "response" {
            if self.compact_reply(&packet) {
                self.after_compact_reply(rpc, &packet).await;
                return Ok(());
            }
            if self.bash_response(rpc, &packet).await {
                return Ok(());
            }
            let id = packet["id"].as_str().unwrap_or_default();
            if self.steering_response(id, &packet) {
                return Ok(());
            }
            if self.events.turn_id() == id && packet["success"] == false {
                self.session.clear_interruption_guard();
            }
            if self.events.turn_id() != id {
                return Ok(());
            }
        }
        if self.events.active() {
            self.progress.update(&packet);
            if self.feed.thinking_packet(&packet) {
                self.feed.mark_changed();
            }
        }
        let request = plan::prompt(&self.session, &packet);
        for msg in self.events.event(request.as_ref().unwrap_or(&packet)) {
            if msg["type"] == "extension_ui_response" {
                rpc.send(&msg).await?;
                continue;
            }
            let method = msg["method"].as_str().unwrap_or_default();
            if msg.get("id").is_some() {
                if let Some(mut dialog) =
                    Dialog::new(&msg, &packet, &self.feed, &self.cwd, self.locale)
                {
                    if self
                        .last_typed
                        .is_some_and(|t| t.elapsed() < super::dialog::IDLE_HOLD)
                    {
                        dialog.note_draft(&self.draft.text);
                    }
                    self.notifier.approval(&self.session);
                    self.dialogs.push_back(dialog);
                    self.pause_auto_resume(true);
                } else if let Some(reply) = self
                    .events
                    .answer(&json!({"id":msg["id"],"error":"unsupported"}))
                {
                    rpc.send(&reply).await?;
                }
            } else if method == "serverRequest/resolved" {
                self.pause_auto_resume(true);
                self.events
                    .resolve_request(msg["params"]["requestId"].as_str().unwrap_or_default());
                self.dialogs.retain(|d| d.id != msg["params"]["requestId"]);
            } else {
                if method == "turn/completed" {
                    self.goal.note_turn(&msg["params"]["turn"]);
                    self.notifier.finish(
                        &self.session,
                        msg["params"]["turn"]["status"] != "completed",
                    );
                    if msg["params"]["turn"]["status"] != "completed" {
                        self.queue.pause();
                    }
                    if self.stopped_by_reject || msg["params"]["turn"]["status"] != "completed" {
                        self.background.disable();
                    }
                    if self.stopped_by_reject {
                        self.stopped_by_reject = false;
                        self.goal.rejected = true;
                        // 用户直接拒绝后本轮正常结束，不自动接着发排队的消息。
                        self.queue.pause();
                        if msg["params"]["turn"]["status"] != "interrupted" {
                            self.feed.note(false, "本轮已停止");
                        }
                    }
                    // 只清停止提示；期间出现的其它提示（错误、状态消息等）保持不动。
                    if self.notice == "正在停止…" {
                        self.notice.clear();
                    }
                    self.note_cache_miss();
                    self.context_percent.take();
                }
                self.feed.update(method, &msg["params"]);
                if method == "turn/completed" {
                    self.finish_turn(&msg["params"]["turn"]);
                }
            }
        }
        if !self.events.active() {
            self.finish_after_settled(rpc).await;
        }
        Ok(())
    }

    pub(super) fn finish_turn(&mut self, turn: &Value) {
        self.bind_original();
        let request_failed = self
            .retry
            .settle(turn, self.after_abort == Some(AfterAbort::Retry));
        if self.retry.ready {
            self.feed
                .note(false, "空输入按 Enter 重试   ↑ 取回刚才的消息");
        }
        if request_failed && let Some(label) = self.environment_source() {
            self.feed.note(
                true,
                format!("{label}。请检查环境配置，或用 /model 切换渠道。"),
            );
        }
    }

    async fn after_compact_reply(&mut self, rpc: &mut Rpc, packet: &Value) {
        if packet["success"] == true {
            self.resend_after_compaction(rpc).await;
        } else {
            self.restore_stale_cache_draft();
        }
    }

    fn note_cache_miss(&mut self) {
        if self.notice.is_empty()
            && let Some(notice) = self.cache_miss_notice()
        {
            self.notice = notice;
        }
    }

    fn steering_response(&mut self, id: &str, packet: &Value) -> bool {
        if packet["command"] != "prompt" || !self.steering.contains_key(id) {
            return false;
        }
        if packet["success"] != true && packet["success"] != false {
            return true;
        }
        let draft = self.steering.remove(id).expect("checked steer id");
        if packet["success"] == false {
            self.rejected_steering.push_back(draft);
            self.feed.note(
                false,
                "追加被拒绝。清空输入后按 ↑ 取回；空输入按 Ctrl+C 放弃一条。",
            );
            self.feed
                .note(true, packet["error"].as_str().unwrap_or("未能追加消息"));
            self.queue.pause();
        } else if packet["data"]["disposition"] == "started" {
            self.events.start(&self.session.session_id(), id);
            self.started = Instant::now();
            self.notifier.start();
            self.progress = Default::default();
            self.idle.touch(Instant::now());
        }
        true
    }

    async fn finish_after_settled(&mut self, rpc: &mut Rpc) {
        self.idle.reset();
        if let Some(action) = self.after_abort.take() {
            let result = match action {
                AfterAbort::Retry => self.retry_turn(rpc).await,
                AfterAbort::Model => self.command(rpc, "/model").await,
            };
            if let Err(error) = result {
                self.feed.note(true, error);
            }
        }
        self.advance_goal(rpc).await;
    }
}

#[cfg(test)]
mod tests;
