//! 扩展快捷键在终端里的入口与冲突提示。
//!
//! 扩展用 `registerShortcut` 注册的键（如 `alt+y`）经 [`ExtensionRunner::get_shortcuts`]
//! 解析后按物理键 id（小写）保存。终端按键命中时调用对应 handler；和内置快捷键冲突的
//! 诊断由 [`conflict_notice`] 收成一行提示，在启动时放进 notice，告诉用户可以在
//! `keybindings.json` 里改键。
//!
//! [`ExtensionRunner::get_shortcuts`]: kiana_extensions::ExtensionRunner::get_shortcuts

use std::sync::Arc;

use indexmap::IndexMap;
use kiana_config::keybindings::KeybindingsManager;
use kiana_core::diagnostics::ResourceDiagnostic;
use kiana_ext_api::types::ShortcutHandler;
use kiana_extensions::ExtensionShortcut;
use kiana_session::AgentSession;

use crate::terminal_ui::matches_key;

/// 会话加载完成后解析出的扩展快捷键与冲突提示。
pub(crate) struct ExtensionKeys {
    shortcuts: IndexMap<String, ExtensionShortcut>,
    notice: String,
}

impl ExtensionKeys {
    /// 读取当前生效的 keybindings 与已加载扩展，算出快捷键表和冲突提示。
    pub(crate) fn load(session: &AgentSession) -> Self {
        let keybindings = KeybindingsManager::create(session.settings_manager().agent_dir())
            .get_effective_config();
        let runner = session.extension_runner();
        let shortcuts = runner.get_shortcuts(&keybindings);
        let notice = conflict_notice(&runner.get_shortcut_diagnostics());
        Self { shortcuts, notice }
    }

    /// 启动时展示给用户的冲突提示；没有冲突时为空串。
    pub(crate) fn notice(&self) -> &str {
        &self.notice
    }

    /// 按键命中的扩展快捷键处理器。
    pub(crate) fn handler(&self, key: &str) -> Option<ShortcutHandler> {
        matching_handler(&self.shortcuts, key)
    }

    /// 按键命中扩展快捷键时执行 handler，返回是否已处理。
    pub(crate) async fn dispatch(&self, session: &AgentSession, key: &str) -> Option<()> {
        let handler = self.handler(key)?;
        handler(session.extension_runner().create_context()).await;
        Some(())
    }
}

/// 在已解析的快捷键表里找第一个匹配物理按键的 handler。
pub(crate) fn matching_handler(
    shortcuts: &IndexMap<String, ExtensionShortcut>,
    key: &str,
) -> Option<ShortcutHandler> {
    shortcuts
        .iter()
        .find(|(binding, _)| matches_key(key, binding))
        .map(|(_, shortcut)| Arc::clone(&shortcut.handler))
}

/// 把冲突诊断收成一行提示；没有诊断时返回空串。
pub(crate) fn conflict_notice(diagnostics: &[ResourceDiagnostic]) -> String {
    let Some(first) = diagnostics.first() else {
        return String::new();
    };
    let more = match diagnostics.len() {
        1 => String::new(),
        count => format!("（共 {count} 条）"),
    };
    format!(
        "扩展快捷键冲突：{}{more}  可在 keybindings.json 里改掉占用的按键。",
        first.message
    )
}

#[cfg(test)]
mod tests;
