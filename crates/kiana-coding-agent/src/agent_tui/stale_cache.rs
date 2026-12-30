//! 长对话久置回来时的发送前确认：估算这条消息的花费，让用户选直接发送、先压缩再发送或取消。

use super::*;
use kiana_session_core::cache_stats::StaleCacheEstimate;
use std::time::{SystemTime, UNIX_EPOCH};

/// 等用户选择怎么发的那条久置消息。
pub(super) struct Pending {
    estimate: StaleCacheEstimate,
}

impl Pending {
    pub(super) fn new(estimate: StaleCacheEstimate) -> Self {
        Self { estimate }
    }

    pub(super) fn notice(&self) -> String {
        self.estimate.notice()
    }
}

impl Ui {
    /// 距上次模型响应超过缓存保留时长、上下文又够长时，给出这条消息的估算花费。
    pub(super) fn stale_cache_prompt(&self) -> Option<StaleCacheEstimate> {
        if self.events.active() || !self.steering.is_empty() {
            return None;
        }
        let model = readonly_commands::selected_model(&self.session)?;
        let tokens = self.session.get_context_usage()?.tokens?;
        let last =
            kiana_session_core::virtual_models::find_latest_response(&self.session.messages())?;
        if last.timestamp <= 0 {
            return None;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis() as f64;
        let idle_ms = (now - last.timestamp as f64).max(0.0);
        let ttl_ms = readonly_commands::cache_retention_ttl_ms(&self.session);
        kiana_session_core::cache_stats::stale_cache_estimate(
            idle_ms,
            ttl_ms,
            tokens,
            model.cost.input,
        )
    }

    /// 返回 `true` 表示已消费这个按键；`false` 交给后续正常按键处理。
    pub(super) async fn stale_cache_key(
        &mut self,
        rpc: &mut Rpc,
        key: &str,
    ) -> Result<bool, String> {
        let is = |s| matches_key(key, s);
        if is("enter") {
            let Some(pending) = self.stale_cache.take() else {
                return Ok(true);
            };
            self.notice.clear();
            let text = self.draft.text.clone();
            if let Err(error) = self.send(rpc, &text).await {
                self.stale_cache = Some(pending);
                self.notice = error;
                return Ok(true);
            }
            self.queue.finish_edit();
            self.keep_text_path = None;
            self.draft = Editor::default();
            self.recalled = None;
            self.restore_displaced_after_send();
        } else if is("ctrl+r") {
            let Some(pending) = self.stale_cache.take() else {
                return Ok(true);
            };
            match self.compact("") {
                Ok(()) => {
                    self.stale_cache_resend = Some(self.draft.text.clone());
                    self.draft = Editor::default();
                    self.recalled = None;
                }
                Err(error) => {
                    self.stale_cache = Some(pending);
                    self.notice = error;
                }
            }
        } else if is("escape") || is("ctrl+c") {
            self.stale_cache = None;
            self.notice.clear();
        } else {
            // 其他按键不吞：撤掉这次确认，交给正常按键处理（编辑草稿等）；
            // 再次提交时还会按同一条件重新判定。
            self.stale_cache = None;
            self.notice.clear();
            return Ok(false);
        }
        Ok(true)
    }

    /// 压缩成功后，把用户选“先压缩再发送”的那句话重新发出去。
    pub(super) async fn resend_after_compaction(&mut self, rpc: &mut Rpc) {
        let Some(text) = self.stale_cache_resend.take() else {
            return;
        };
        if let Err(error) = self.send(rpc, &text).await {
            self.draft = Editor::new(text);
            self.notice = error;
        } else {
            self.queue.finish_edit();
            self.keep_text_path = None;
            self.recalled = None;
            if self.draft.text.is_empty() && !self.draft.rejected {
                self.restore_displaced_after_send();
            }
        }
    }

    /// 压缩失败或取消后，把暂存的那句话放回输入框。
    pub(super) fn restore_stale_cache_draft(&mut self) {
        if let Some(text) = self.stale_cache_resend.take() {
            self.draft = Editor::new(text);
        }
    }
}
