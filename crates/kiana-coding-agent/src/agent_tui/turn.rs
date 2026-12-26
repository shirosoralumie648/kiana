//! Messages and ordered responses on the in-process session channel.
use super::*;

#[derive(Default)]
pub(super) struct Retry {
    request: Option<Value>,
    pub(super) ready: bool,
}

impl Ui {
    pub(super) async fn retry_turn(&mut self, rpc: &mut Rpc) -> Result<(), String> {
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
        self.feed.note(false, "已重试上一条消息");
        Ok(())
    }

    pub(super) async fn send(&mut self, rpc: &mut Rpc, text: &str) -> Result<(), String> {
        if text.trim().is_empty() && self.images.is_empty() {
            return Ok(());
        }
        // The session resolves registered extension commands before model
        // preflight. A local command takes text only. Keep queued images for
        // the next conversation request, just like built-in panels do.
        let extension = text.strip_prefix('/').is_some_and(|s| {
            let name = s.split_once(' ').map_or(s, |(name, _)| name);
            self.session.extension_runner().get_command(name).is_some()
        });
        if !extension && readonly_commands::selected_model_id(&self.session).is_none() {
            return Err("尚未选择对话模型。用 /model 查看可用模型，/runtime 核对配置。".into());
        }
        if self.approval.is_some() {
            return Err("请先完成计划确认。".into());
        }
        let busy = self.events.active();
        let id = Uuid::new_v4().to_string();
        // A turn can settle between the last painted delta and dispatch.
        // Let the host start a normal prompt if it is already idle when it
        // receives the request. An unconditional steer would wait forever.
        let images: &[Value] = if extension { &[] } else { &self.images };
        let message = if extension || self.references.is_empty() {
            text.to_owned()
        } else {
            self.expand_references(text).await?
        };
        let mut request = json!({"type":"prompt","id":id,"message":message,"images":images});
        if busy {
            request["streamingBehavior"] = json!("steer");
        }
        rpc.send(&request).await.map_err(|e| e.to_string())?;
        if busy {
            self.steering.insert(id);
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
        if !extension {
            self.interruption = None;
            self.references.retain(|r| !r.included(text));
        }
        let mut label = text.to_owned();
        if !images.is_empty() {
            label.push_str(&format!("   [图片 × {}]", images.len()));
            self.images.clear();
        }
        self.feed.user(label);
        if !text.trim().is_empty() && self.history.last().map(String::as_str) != Some(text) {
            self.history.push(text.to_owned());
        }
        Ok(())
    }

    pub(super) async fn receive(&mut self, rpc: &mut Rpc, packet: Value) -> io::Result<()> {
        self.compaction_event(&packet);
        if self.feed.extension_update(&packet) {
            return Ok(());
        }
        let _ = self.feed.hook_notification(&packet);
        if packet["type"] == "response" {
            if self.compact_reply(&packet) {
                return Ok(());
            }
            let id = packet["id"].as_str().unwrap_or_default();
            if self.steering.remove(id) {
                if packet["success"] == false {
                    self.feed
                        .note(true, packet["error"].as_str().unwrap_or("未能追加消息"));
                    self.queue.pause();
                } else if packet["data"]["disposition"] == "started" {
                    self.events.start(&self.session.session_id(), id);
                    self.started = Instant::now();
                    self.notifier.start();
                    self.progress = Default::default();
                }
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
                self.dialogs.retain(|d| d.id != msg["params"]["requestId"]);
            } else {
                if method == "turn/completed" {
                    self.notifier.finish(
                        &self.session,
                        msg["params"]["turn"]["status"] != "completed",
                    );
                    if msg["params"]["turn"]["status"] != "completed" {
                        self.queue.pause();
                    }
                    if self.stopped_by_reject {
                        self.stopped_by_reject = false;
                        // 用户直接拒绝后本轮正常结束，不自动接着发排队的消息。
                        self.queue.pause();
                        if msg["params"]["turn"]["status"] != "interrupted" {
                            self.feed.note(false, "本轮已停止");
                        }
                    }
                    self.context_percent.take();
                }
                self.feed.update(method, &msg["params"]);
                if method == "turn/completed" {
                    self.retry.ready =
                        self.retry.request.is_some() && msg["params"]["turn"]["status"] == "failed";
                    if self.retry.ready {
                        self.feed
                            .note(false, "空输入按 Enter 重试   ↑ 取回刚才的消息");
                    } else {
                        self.retry.request = None;
                    }
                }
                if method == "turn/completed"
                    && msg["params"]["turn"]["status"] == "failed"
                    && let Some(label) = self.environment_source()
                {
                    self.feed.note(
                        true,
                        format!("{label}。请检查环境配置，或用 /model 切换渠道。"),
                    );
                }
            }
        }
        Ok(())
    }
}
