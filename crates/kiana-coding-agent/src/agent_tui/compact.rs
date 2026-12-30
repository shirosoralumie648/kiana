//! Keep the terminal event loop alive while stopping and compacting.
//! Do not issue a second RPC that could consume this response.
use super::*;

pub(super) struct Pending {
    id: String,
    instructions: Option<String>,
    cancelled: bool,
}

impl Ui {
    pub(super) fn compact(&mut self, instructions: &str) -> Result<(), String> {
        self.ensure_writable()?;
        if self.compaction.is_some() || self.session.is_compacting() {
            return Err("正在压缩上下文。".into());
        }
        if self.approval.is_some() {
            return Err("请先完成计划审批。".into());
        }
        self.queue.pause();
        let busy = self.events.active() || !self.steering.is_empty();
        if busy {
            self.interrupt();
        }
        self.compaction = Some(Pending {
            id: Uuid::new_v4().to_string(),
            instructions: Some(instructions.into()),
            cancelled: false,
        });
        self.notice = if busy {
            "正在停止当前回合，随后压缩…"
        } else {
            "正在压缩上下文…  Esc 取消"
        }
        .into();
        Ok(())
    }

    pub(super) fn stop_compaction(&mut self) {
        if let Some(job) = self.compaction.as_mut() {
            if job.instructions.is_some() {
                self.compaction = None;
                if let Some(text) = self.stale_cache_resend.take() {
                    self.draft = Editor::new(text);
                }
                self.notice = "已取消压缩。".into();
            } else {
                job.cancelled = true;
                self.session.abort_compaction();
                self.notice = "正在取消压缩…".into();
            }
        }
    }

    pub(super) async fn poll_compaction(&mut self, rpc: &mut Rpc) -> io::Result<bool> {
        if self.events.active() || !self.steering.is_empty() || self.session.agent().is_streaming()
        {
            return Ok(false);
        }
        let Some(job) = self.compaction.as_mut() else {
            return Ok(false);
        };
        let Some(instructions) = job.instructions.take() else {
            return Ok(false);
        };
        rpc.send(&json!({"type":"compact","id":job.id,"customInstructions":instructions}))
            .await?;
        self.notice = "正在压缩上下文…  Esc 取消".into();
        Ok(true)
    }

    pub(super) fn compaction_event(&mut self, packet: &Value) {
        if self.compaction.is_some() {
            // An explicit /compact has a dedicated RPC response.
            return;
        }
        if packet["type"] == "compaction_end" && packet["result"].is_object() {
            self.compaction_done(&packet["result"]);
        } else {
            self.feed.compaction_event(packet);
        }
    }

    fn compaction_done(&mut self, result: &Value) {
        self.context_percent.take();
        let (turns, count) = self.session.compaction_counts();
        self.feed.compaction_summary(result, Some(turns));
        if count >= 3 {
            self.feed
                .note(false, "多次压缩可能丢失细节，建议新开会话。");
        }
    }

    pub(super) fn compact_reply(&mut self, packet: &Value) -> bool {
        let Some(job) = self.compaction.as_ref() else {
            return false;
        };
        if packet["id"] != job.id {
            return false;
        }
        let cancelled = job.cancelled;
        if cancelled {
            self.restore_stale_cache_draft();
            if packet["success"] == true {
                self.feed = Feed::load(&self.session, self.work);
                self.compaction_done(&packet["data"]);
                self.scroll = 0;
                self.notice = "压缩已完成。".into();
            } else {
                self.notice = "已取消压缩。".into();
            }
        } else if packet["success"] == true {
            self.feed = Feed::load(&self.session, self.work);
            self.compaction_done(&packet["data"]);
            self.scroll = 0;
            self.notice.clear();
        } else {
            let reason = packet["error"].as_str().unwrap_or("模型暂时无法生成摘要");
            self.feed.compaction_failure(reason);
            self.notice.clear();
        }
        self.compaction = None;
        true
    }
}
