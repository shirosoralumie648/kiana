//! A stopped process leaves history, never permission to silently send it.
use super::*;
use crate::terminal_ui::style::*;
use kiana_session::agent_session::{
    InterruptedState, InterruptedTask, interrupted_continuation_prompt,
};
use kiana_tui::text::visible_width;

const HEADLINE: &str = "上次在这里中断。尚未重新发送。";

pub(super) struct Pending {
    task: InterruptedTask,
    automatic: Option<Instant>,
}

impl Pending {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.automatic.map(|at| at + Duration::from_secs(2))
    }
}

impl Ui {
    pub(super) fn pause_auto_resume(&mut self, interacted: bool) {
        if interacted && let Some(pending) = self.interruption.as_mut() {
            pending.automatic = None;
        }
    }

    pub(super) fn show_interruption(&mut self) {
        if self.work || !self.local_project {
            return;
        }
        let Some(task) = self.session.interrupted_task() else {
            if self.draft.text.is_empty()
                && self.images.is_empty()
                && let Some(rd) = self.session.interrupted_restart_draft()
            {
                self.draft = Editor::new(rd.text);
                self.restart_draft = true;
                self.notice = if rd.has_images {
                    "请重新附上图片，确认后再发送。"
                } else {
                    "已取回原问题，请核对已完成的操作再发送。"
                }
                .into();
            } else if self.session.interrupted_last_dismissed() {
                self.feed
                    .note(false, "已停止之前的任务，保留原记录和文件。");
            }
            return;
        };
        self.restart_draft = false;
        let auto = task.steps.is_empty()
            && !task.has_images
            && self.draft.text.is_empty()
            && self.images.is_empty()
            && self.session.settings_manager().is_project_trusted()
            && self.session.settings_manager().resume_interrupted()
            && self.session.interruption_auto_budget_ok(&task);
        let partial = self.session.interrupted_partial(&task);
        self.feed.note(false, describe(&task, partial.as_deref()));
        if auto {
            self.notice = "已开启自动继续。输入任意内容会留在当前页。".into();
        }
        self.interruption = Some(Pending {
            task,
            automatic: auto.then(Instant::now),
        });
    }

    pub(super) fn recovery_actions(
        &self,
        w: usize,
        before: &mut Vec<String>,
        hits: &mut Hits<Target>,
    ) {
        if w < 24 {
            for (label, cmd) in [
                ("继续", "/recover continue"),
                ("重新来", "/recover restart"),
                ("不用了", "/recover discard"),
            ] {
                let y = before.len();
                hits.row(0, y, visible_width(label).min(w), Target::Command(cmd));
                before.push(self.theme.ink(Blue, &clip(label, w)));
            }
            return;
        }
        let mut line = String::new();
        for (label, cmd) in [
            ("继续", "/recover continue"),
            ("重新来", "/recover restart"),
            ("不用了", "/recover discard"),
        ] {
            let x = visible_width(&line);
            let n = visible_width(label);
            if x + n > w {
                break;
            }
            hits.row(x, before.len(), n, Target::Command(cmd));
            line.push_str(label);
            line.push_str("   ");
        }
        before.push(self.theme.ink(Blue, &clip(line.trim_end(), w)));
    }

    pub(super) async fn recover_task(&mut self, rpc: &mut Rpc, args: &str) -> Result<(), String> {
        self.idle()?;
        let pending = self
            .interruption
            .as_mut()
            .ok_or("这里没有待核对的中断任务。")?;
        pending.automatic = None;
        let task = pending.task.clone();
        if self.session.interrupted_task().as_ref() != Some(&task) {
            self.interruption = None;
            return Err("会话状态已变化，未继续之前的任务。".into());
        }
        match args {
            "" => {
                let partial = self.session.interrupted_partial(&task);
                self.feed.note(false, describe(&task, partial.as_deref()));
            }
            "discard" => {
                let closed = self.closed_card(&task);
                self.session.dismiss_interrupted_task(&task)?;
                self.feed.replace_notes(HEADLINE, &closed);
                self.interruption = None;
                self.restart_draft = false;
                self.feed
                    .note(false, "已停止之前的任务，保留原记录和文件。");
            }
            "restart" => {
                if !self.draft.text.is_empty()
                    || !self.images.is_empty()
                    || !self.references.is_empty()
                {
                    return Err("请先保存当前草稿或移除附件，再取回原问题。".into());
                }
                let closed = self.closed_card(&task);
                self.session.restart_interrupted_task(&task)?;
                self.feed.replace_notes(HEADLINE, &closed);
                self.draft = Editor::new(task.original);
                self.recalled = None;
                self.interruption = None;
                self.restart_draft = true;
                self.notice = if task.has_images {
                    "请重新附上图片，确认后再发送。"
                } else {
                    "已取回原问题，请核对已完成的操作再发送。"
                }
                .into();
            }
            "continue" => {
                if !self.images.is_empty() || !self.references.is_empty() {
                    return Err("请先移除当前附件，避免混入原任务。".into());
                }
                self.session.prepare_interrupted_task(&task)?;
                let prompt = interrupted_continuation_prompt(&task);
                self.restart_draft = false;
                if let Err(error) = self.send(rpc, &prompt).await {
                    self.session.clear_interruption_guard();
                    return Err(error);
                }
            }
            _ => {
                return Err(
                    "使用 /recover continue、/recover restart 或 /recover discard。".into(),
                );
            }
        }
        Ok(())
    }

    /// 用户选完以后的卡片：留下做到哪了供核对，不再列已经用不了的三个命令。
    fn closed_card(&self, task: &InterruptedTask) -> String {
        let partial = self.session.interrupted_partial(task);
        format!("之前做到这里。{}", progress(task, partial.as_deref()))
    }

    pub(super) fn auto_resume_ready(&self) -> bool {
        self.interruption
            .as_ref()
            .and_then(|p| p.automatic)
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(2))
            && !self.overlay_open()
            && !self.events.active()
            && self.draft.text.is_empty()
            && self.exit.is_none()
    }

    pub(super) async fn resume_after_paint(&mut self, rpc: &mut Rpc) -> bool {
        if !self.dialogs.is_empty() || self.approvals.active() || self.events.active() {
            self.pause_auto_resume(true);
        }
        if !self.auto_resume_ready() {
            return false;
        }
        let Some(task) = self.interruption.as_ref().map(|p| p.task.clone()) else {
            return false;
        };
        if !self.session.record_auto_continue(&task).unwrap_or(false) {
            self.pause_auto_resume(true);
            return false;
        }
        if let Err(error) = self.recover_task(rpc, "continue").await {
            self.feed.note(true, error);
        }
        true
    }
}

fn clean_inline(text: &str, max_chars: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

/// 等用户决定时的卡片：标题、做到哪了、三个选择。
fn describe(task: &InterruptedTask, partial: Option<&str>) -> String {
    format!(
        "{HEADLINE}{}\n/recover continue 继续 · /recover restart 取回草稿 · /recover discard 不用了",
        progress(task, partial)
    )
}

/// 做到哪了：每一步的结果，和中断前收到的文字。
fn progress(task: &InterruptedTask, partial: Option<&str>) -> String {
    let mut text = String::new();
    if task.steps.is_empty() {
        text.push_str("没有记录到工具执行。");
    }
    for step in task.steps.iter().take(12) {
        let label = match step.state {
            InterruptedState::Completed => "已有成功回执",
            InterruptedState::Failed => "工具报错",
            InterruptedState::NotExecuted => "未执行",
            InterruptedState::Unknown => "结果未知，请核对",
        };
        let name = step
            .tool
            .chars()
            .filter(|c| !c.is_control())
            .take(60)
            .collect::<String>();
        let summary = if step.summary.trim().is_empty() {
            String::new()
        } else {
            format!(" · {}", clean_inline(&step.summary, 60))
        };
        text.push_str(&format!("\n{name}{summary} · {label}"));
    }
    if task.steps.len() > 12 {
        text.push_str(&format!(
            "\n还有 {} 步，请查看原对话。",
            task.steps.len() - 12
        ));
    }
    if let Some(part) = partial.filter(|p| !p.trim().is_empty()) {
        text.push_str(&format!(
            "\n中断前已收到的内容（未落盘）：{}",
            clean_inline(part, 120)
        ));
    }
    text
}

#[cfg(test)]
mod tests;
