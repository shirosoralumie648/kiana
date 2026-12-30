use super::*;

impl Ui {
    pub(in crate::agent_tui) fn closeout_labels(&self) -> [&'static str; 3] {
        match self.locale {
            Locale::Chinese => [
                "允许助手再发 5 分钟请求，保留窗口",
                "只做完已发出的请求，保留窗口",
                "停止这些任务并退出",
            ],
            Locale::English => [
                "Allow 5 more minutes of requests and stay",
                "Finish sent requests only and stay",
                "Stop these tasks and quit",
            ],
        }
    }

    pub(in crate::agent_tui) fn closeout_hint(&self) -> &'static str {
        match self.locale {
            Locale::Chinese => "Esc 返回，保留原许可。外部命令不受限，仍可能收费。Enter 确认",
            Locale::English => {
                "Esc keeps current limits. External calls may still cost money. Enter applies."
            }
        }
    }

    pub(in crate::agent_tui) async fn decide_closeout(
        &mut self,
        choice: usize,
    ) -> Result<(), String> {
        self.ensure_writable()?;
        self.idle()?;
        let ids = std::mem::take(&mut self.background.decision);
        if ids.is_empty() || ids != self.background.paid || !self.direct_agent() {
            return Err("后台任务已变化，请用 /tasks 核对。".into());
        }
        self.background.disable();
        let sid = self.session.session_id();
        let action = match choice {
            0 => "continue 5",
            1 => "finish",
            _ => "cancel",
        };
        for id in &ids {
            if self.session.session_id() != sid || !self.session.is_idle() {
                return Err("会话已变化，请用 /tasks 核对。".into());
            }
            let command = format!("/tasks closeout {action} {id}");
            panel_commands::execute_headless(&self.session, &command)
                .await
                .ok_or("无法处理后台任务。")??;
        }
        if choice == 2 {
            self.exit = Some(Exit::Quit);
        } else {
            self.background.confirmed = ids;
            self.feed.note(
                false,
                match (self.locale, choice) {
                    (Locale::Chinese, 0) => {
                        "后台助手可再发 5 分钟请求。剩余额度未知，/tasks 可停止。"
                    }
                    (Locale::Chinese, _) => "后台助手只完成已发出的请求。外部命令仍可能收费。",
                    (Locale::English, 0) => {
                        "5 more minutes allowed. Budget unknown. Stop with /tasks."
                    }
                    (Locale::English, _) => {
                        "Only sent requests will finish. External charges may still apply."
                    }
                },
            );
        }
        Ok(())
    }
}
