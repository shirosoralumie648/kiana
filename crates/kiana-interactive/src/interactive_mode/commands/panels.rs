//! Routes built-in TUI panel commands before ordinary messages.

use super::super::InteractiveMode;

impl InteractiveMode {
    /// 尝试把一条输入作为面板命令处理。
    ///
    /// 返回 `true` 表示已经处理（成功打开面板或显示用法），调用方必须清空编辑器并
    /// `return`；`false` 表示不是面板命令，继续走内置/bash/消息分支。
    ///
    /// `text` 已由 `dispatch_submit` 做 JS `trim`；这里仍按防御性再 trim 一次。
    pub(crate) fn try_dispatch_panel_command(&mut self, text: &str) -> bool {
        let text = text.trim();
        // `/work` 与 `/restore` 的输出依赖账本/checkpoint I/O，因此异步执行；
        // 分派本身仍保持同步签名，与其它面板命令一致。
        if text == "/work"
            || text.starts_with("/work ")
            || text == "/restore"
            || text.starts_with("/restore ")
        {
            let input = text.to_string();
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                if let Some(inner) = weak.upgrade() {
                    InteractiveMode { inner }.handle_text_command(&input).await;
                }
            });
            return true;
        }
        if text == "/permissions" {
            self.show_permissions_selector();
            return true;
        }
        if text.starts_with("/permissions ") {
            self.show_warning("Usage: /permissions");
            return true;
        }
        if text == "/hooks" {
            self.show_hooks_selector();
            return true;
        }
        if text.starts_with("/hooks ") {
            self.show_warning("Usage: /hooks");
            return true;
        }
        if text == "/tasks" {
            self.show_tasks_selector();
            return true;
        }
        if text.starts_with("/tasks ") {
            self.show_warning("Usage: /tasks");
            return true;
        }
        if text == "/queue" {
            self.show_queue_selector();
            return true;
        }
        if text.starts_with("/queue ") {
            let translator = self.inner.borrow().render_core_host.translator();
            self.show_warning(&translator.t("queue.usage", &[]));
            return true;
        }
        false
    }
}

impl InteractiveMode {
    /// 执行 `/work` / `/restore` 并把稳定文本写进聊天区；用法错误显示 warning。
    pub(crate) async fn handle_text_command(&mut self, text: &str) {
        let session = self.session();
        match kiana_session::panel_commands::execute_headless(&session, text).await {
            Some(Ok(output)) => self.show_panel_text(&output),
            Some(Err(message)) => self.show_warning(&message),
            None => self.show_warning(kiana_session::panel_commands::WORK_COMMAND_USAGE),
        }
    }
}
