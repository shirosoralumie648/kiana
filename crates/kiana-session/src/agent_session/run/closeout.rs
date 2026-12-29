//! 正常回合结束时限制后台受管请求。

use super::*;

impl AgentSession {
    pub(in crate::agent_session) fn background_origin(
        &self,
    ) -> ((Option<i64>, Option<String>), String) {
        (
            self.core.active_notification_scope(),
            self.current_turn_id(),
        )
    }
}

impl Core {
    pub(super) async fn begin_background_closeout(&self) {
        if !self.agent_run_abort_requested.load(Ordering::SeqCst)
            && let Some(manager) = self
                .continuity
                .as_ref()
                .and_then(|c| c.background_manager())
        {
            let scope = crate::background::CloseoutScope::Session {
                parent_session_id: self.session_id(),
            };
            match manager.begin_closeout(scope).await {
                Ok(summary)
                    if !summary.still_running.is_empty()
                        || !summary.wrapping_up.is_empty()
                        || manager.has_registered_tasks(&self.session_id()) =>
                {
                    self.emit(AgentSessionEvent::HookNotification {
                        message: crate::panel_commands::sanitize_closeout_notice(&format!("{}\n用 /tasks closeout finish、/tasks closeout continue <分钟> 或 /tasks closeout stop 选择。", summary.notice)),
                        level: "info".to_string(), hook_event: "background_closeout".to_string(),
                    });
                }
                Err(error) => self.emit(AgentSessionEvent::HookNotification {
                    message: format!("后台收尾摘要读取失败：{error}；新的受管调用暂不放行。"),
                    level: "warning".to_string(),
                    hook_event: "background_closeout".to_string(),
                }),
                _ => {}
            }
        }
    }
}
