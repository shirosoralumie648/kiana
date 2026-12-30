//! Reset skill overrides when the session ends.

use super::*;

impl Core {
    /// 会话结束时静默恢复覆盖状态（不写会话、不发事件）。
    pub(in crate::agent_session) fn reset_skill_runtime_state(&self) {
        let _activity = self.follower_activity();
        let state = {
            let mut guard = self.skill_state();
            std::mem::take(&mut guard.overrides)
        };
        if let Some(base) = state.base
            && !self.with_session(SessionManager::is_read_only)
        {
            let current_model = self.current_model();
            if let Some(model) = base.model
                && !models_equal(current_model.as_ref(), Some(&model))
            {
                self.agent.set_model(model);
                self.rebuild_builtin_tool_definitions();
            }
            if self.agent.thinking_level() != base.thinking_level {
                self.agent.set_thinking_level(base.thinking_level);
            }
        }
        let hooks_changed = {
            let mut state = self.skill_state();
            let changed = state
                .hooks_fingerprint
                .as_deref()
                .is_some_and(|value| value != "[]");
            state.hooks_fingerprint = None;
            changed
        };
        if hooks_changed {
            let runner = self.rebuild_hooks_from_settings();
            *lock(&self.hook_runner) = runner;
        }
    }
}
