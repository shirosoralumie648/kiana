//! 只读跟随：另一个窗口持有写租约时，本窗口实时刷新内容并拒绝发送与审批。
//!
//! 写者窗口也会轮询接手请求；收到请求后刷盘并释放租约，转为只读，让新窗口接手。
use super::*;
use crate::terminal_ui::style::{Peach, clip};
use kiana_session_core::session_writer_lease::DEFAULT_TAKEOVER_TIMEOUT;

#[derive(Default)]
pub(super) struct Follower {
    last_poll: Option<Instant>,
    last_error: Option<String>,
}

impl Follower {
    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.last_poll.map(|last| last + Duration::from_millis(250))
    }
}

impl Ui {
    /// 只读跟随刷新与写者协作降级轮询，最多每 250 毫秒检查一次。
    pub(super) async fn poll_follower(&mut self) -> bool {
        let now = Instant::now();
        if self
            .follower
            .last_poll
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(250))
        {
            return false;
        }
        self.follower.last_poll = Some(now);
        if self.session.is_read_only() {
            match self
                .session
                .adopt_external_entries_on_session_thread()
                .await
            {
                Ok(true) => {
                    self.follower.last_error = None;
                    self.reload_following();
                    true
                }
                Ok(false) => {
                    self.follower.last_error = None;
                    false
                }
                Err(_) => {
                    let message = "读取会话更新失败，稍后会自动重试。".to_string();
                    if self.follower.last_error.as_deref() == Some(message.as_str()) {
                        false
                    } else {
                        self.follower.last_error = Some(message.clone());
                        self.notice = message;
                        true
                    }
                }
            }
        } else if self.session.poll_takeover_request() {
            self.follower.last_error = None;
            self.notice = "另一个窗口已接手，当前窗口转为只看。".into();
            self.reload_following();
            true
        } else {
            false
        }
    }

    fn reload_following(&mut self) {
        let feed = Feed::load(&self.session, self.work);
        self.history = feed.history();
        self.bash.history = feed.bash_commands();
        self.feed = feed;
        self.context_percent.take();
    }

    /// 顶部只读提示条；只有只读跟随时出现。
    pub(super) fn follower_banner(&self, width: usize) -> Option<String> {
        if !self.session.is_read_only() {
            return None;
        }
        Some(self.theme.ink(
            Peach,
            &clip("正在另一个窗口使用 · 只读跟随 · 输入 /takeover 接手", width),
        ))
    }

    /// 只读时禁止对审批卡或扩展对话框做出任何提交，只允许 Ctrl+D 退出。
    pub(super) async fn follower_key(
        &mut self,
        rpc: &mut Rpc,
        key: &str,
        rows: usize,
    ) -> Result<(), String> {
        if self.session.is_read_only() && !self.dialogs.is_empty() && !matches_key(key, "ctrl+d") {
            return Err(
                "会话正在另一个窗口使用，当前窗口为只读，不能审批。请先接手这个会话。".into(),
            );
        }
        Box::pin(self.key(rpc, key, rows)).await
    }

    /// 只读窗口拒绝所有会写入会话或提交审批的操作。
    pub(super) fn ensure_writable(&self) -> Result<(), String> {
        if self.session.is_read_only() {
            return Err(
                "会话正在另一个窗口使用，当前窗口为只读，不能发送或审批。请先输入 /takeover 接手。"
                    .into(),
            );
        }
        Ok(())
    }

    /// 从只读跟随接手成为唯一写者。
    pub(super) async fn takeover(&mut self) -> Result<(), String> {
        if !self.session.is_read_only() {
            return Err("当前窗口已经在使用这个会话。".into());
        }
        self.session
            .upgrade_to_writer_checked(DEFAULT_TAKEOVER_TIMEOUT)
            .await
            .map_err(|error| {
                if error.to_string().contains("Session file is busy") {
                    "接手失败：另一个窗口仍在写入这个会话，请稍后再试。".to_string()
                } else if error.to_string().starts_with("接手模型")
                    || error.to_string().starts_with("接手结果")
                {
                    error.to_string()
                } else {
                    "接手失败：暂时无法接管这个会话，请稍后再试。".to_string()
                }
            })?;
        self.follower.last_error = None;
        self.follower.last_poll = Some(Instant::now());
        self.reload_following();
        self.notice = "已接手会话，现在可以发送和审批。".into();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
