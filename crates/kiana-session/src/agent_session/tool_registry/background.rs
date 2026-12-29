//! 为会话内 bash 注入后台管理与发起轮身份。

use super::*;

impl Core {
    pub(super) fn wrap_background_bash(&self, tools: &mut [AgentTool]) {
        // `bash background=true`：工具层不依赖会话，由这里注入后台任务能力。continuity
        // 关闭时仍包装，让 `background=true` 得到明确错误而不是静默前台执行。
        let background_manager = self
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.background_manager())
            .cloned();
        let parent_session_id = self.session_id();
        let scope_core = Arc::clone(&self.self_ref);
        let scope_provider: crate::background::tool::BackgroundScopeProvider =
            Arc::new(move || {
                lock(&scope_core)
                    .upgrade()
                    .map(|core| core.active_notification_scope())
                    .unwrap_or((None, None))
            });
        let timeout_policy = kiana_tools::bash::TimeoutPolicy::from_shell_settings(
            &self.settings_manager.get_shell_settings(),
        );
        let turn_core = Arc::clone(&self.self_ref);
        let turn_provider: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(move || {
            lock(&turn_core)
                .upgrade()
                .map(|core| {
                    format!(
                        "{}:{}",
                        core.run_sequence.load(Ordering::SeqCst),
                        core.turn_index.load(Ordering::SeqCst)
                    )
                })
                .unwrap_or_else(|| "unknown".to_string())
        });
        for tool in tools {
            if tool.name == "bash" {
                let wrapped = crate::background::tool::wrap_bash_with_turn(
                    tool.clone(),
                    background_manager.clone(),
                    parent_session_id.clone(),
                    Some(Arc::clone(&scope_provider)),
                    timeout_policy,
                    Some(Arc::clone(&turn_provider)),
                );
                *tool = wrapped;
            }
        }
    }
}
