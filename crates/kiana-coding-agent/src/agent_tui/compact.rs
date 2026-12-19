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
        if self.compaction.is_some() || self.session.is_compacting() {
            return Err("正在压缩对话。".into());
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
            "正在压缩对话…  Esc 取消"
        }
        .into();
        Ok(())
    }

    pub(super) fn stop_compaction(&mut self) {
        if let Some(job) = self.compaction.as_mut() {
            if job.instructions.is_some() {
                self.compaction = None;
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
        self.notice = "正在压缩对话…  Esc 取消".into();
        Ok(true)
    }

    pub(super) fn compact_reply(&mut self, packet: &Value) -> bool {
        let Some(job) = self.compaction.as_ref() else {
            return false;
        };
        if packet["id"] != job.id {
            return false;
        }
        if packet["success"] == true {
            self.context_percent.take();
            self.feed = Feed::load(&self.session, self.work);
            let kept = self.session.message_count();
            let before = packet["data"]["tokensBefore"].as_u64().unwrap_or_default();
            self.feed.note(
                false,
                format!("已压缩，保留了 {kept} 条上下文消息（含摘要）  ·  压缩前 {before} tokens"),
            );
            self.scroll = 0;
        } else if job.cancelled {
            self.feed.note(false, "已取消压缩。");
        } else {
            let reason = packet["error"].as_str().unwrap_or("模型暂时无法生成摘要");
            self.feed
                .note(true, format!("压缩未完成  ·  {}", feed::literal(reason)));
        }
        self.notice.clear();
        self.compaction = None;
        true
    }
}
