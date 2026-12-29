//! IDE 回合上下文的运行时获取。

use super::*;

impl Core {
    pub(super) fn turn_context_runtime(&self) -> Option<IdeRuntimeHandle> {
        if self
            .settings_manager
            .get_ide_settings()
            .context_sharing
            .enabled
        {
            lock(&self.ide_runtime).clone()
        } else {
            None
        }
    }
}
