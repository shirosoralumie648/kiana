//! The desk uses its own session with the shared preference editor.
use super::*;
use crate::agent_tui::Controls;
use crate::terminal_ui::shell::commands;
use kiana_session::panel_commands;

impl Ui {
    pub(super) async fn preferences(&mut self, cmd: &str, args: &str) -> Result<()> {
        if self.client.busy() || self.pending.is_some() {
            return Err("请等当前对话完成后再调整设置。".into());
        }
        if cmd == "permissions" && args == "report" {
            let policy = panel_commands::format_permissions(&self.session);
            let sandbox = panel_commands::format_sandbox_status(&self.session.sandbox_status());
            self.go(Page::Document(
                "权限和沙箱".into(),
                format!("{policy}\n\n{sandbox}"),
            ));
            return Ok(());
        }
        self.controls = Some(Controls::open(self.session.clone(), cmd, args, self.locale).await?);
        self.close_preferences();
        Ok(())
    }
    fn close_preferences(&mut self) {
        if let Some(message) = self.controls.as_ref().and_then(Controls::finished) {
            self.controls = None;
            self.message = message;
        }
    }
    pub(super) async fn control_input(&mut self, input: Input) {
        if let Some(controls) = &mut self.controls {
            if let Some(detail) = Box::pin(controls.input(input)).await {
                let title = controls.detail_title();
                let resume = self.controls.take();
                self.go(Page::Document(title.into(), detail));
                self.suspended_controls = resume;
            }
            self.close_preferences();
        }
    }
    pub(super) async fn shared_updates(&mut self, screen: &Screen) -> bool {
        let mut draw = false;
        if let Some(controls) = &mut self.controls {
            draw |= controls.poll().await;
            self.close_preferences();
        }
        let Some(link) = self.nav.link.clone() else {
            return draw;
        };
        let pending = self.progress.action
            + self.approvals.cards.len()
            + usize::from(self.session.has_dispatch_card() || self.session.has_private_brief());
        draw |= self
            .nav
            .update(
                &self.session,
                self.pending.is_some() || self.client.busy(),
                pending,
                &mut self.message,
            )
            .await;
        if let Some(cmd) = link.command(&mut self.message) {
            screen.begin_submission();
            if self.form.is_some()
                || self.cmd.is_some()
                || self.search.is_some()
                || self.controls.is_some()
                || self.ultra.visible()
                || self.approvals.active()
            {
                self.message = "请先完成当前对话框，再执行跨标签命令。".into();
            } else if let Err(e) = Box::pin(self.command(&cmd)).await {
                self.message = e;
            }
            draw = true;
        }
        draw
    }
    pub(super) fn route(&mut self, cmd: &str, args: &str, raw: &str) -> bool {
        let Some(link) = &self.nav.link else {
            return false;
        };
        if cmd == "work" && args.is_empty() {
            return true;
        }
        if cmd == "agent" && args.is_empty() {
            link.switch("");
            return true;
        }
        if commands::agent_command(cmd) {
            self.message = link.offer(raw);
            return true;
        }
        false
    }

    pub(super) fn cycle_permission(&mut self) -> Result<()> {
        if self.client.busy() || self.pending.is_some() {
            return Err("请等当前对话完成后再调整权限。".into());
        }
        if self.session.plan_state().plan_mode {
            return Err("计划模式中为只读。".into());
        }
        let mode = crate::terminal_ui::shortcuts::next_permission(self.session.permission_mode());
        self.session.set_permission_mode(mode);
        if self.session.permission_mode() != Some(mode) {
            return Err("当前策略不允许这个权限档位。".into());
        }
        self.message = format!(
            "已切到{} · {}",
            self.locale.permission(Some(mode)),
            mode.ui_summary()
        );
        Ok(())
    }

    pub(super) fn section(&self) -> usize {
        match self.page.group() {
            0 => 0,
            1 | 2 | 5 => 1,
            _ => 2,
        }
    }
    pub(super) fn change_section(&mut self, key: &str) -> bool {
        let Some(index) = crate::terminal_ui::shortcuts::section(key, self.section()) else {
            return false;
        };
        self.root([Page::Home, Page::Progress, Page::Teams][index].clone());
        true
    }
}
