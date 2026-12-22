//! A stopped process leaves history, never permission to silently send it.
use super::*;
use crate::terminal_ui::style::*;
use kiana_session::agent_session::{InterruptedState, InterruptedTask};
use kiana_tui::text::visible_width;

pub(super) struct Pending {
    task: InterruptedTask,
    automatic: Option<Instant>,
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
            return;
        };
        let auto = task.steps.is_empty()
            && !task.has_images
            && self.draft.text.is_empty()
            && self.images.is_empty()
            && self.session.settings_manager().is_project_trusted()
            && self.session.settings_manager().resume_interrupted();
        self.feed.note(false, describe(&task));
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
            "" => self.feed.note(false, describe(&task)),
            "discard" => {
                self.session.dismiss_interrupted_task(&task)?;
                self.interruption = None;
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
                self.draft = Editor::new(task.original);
                self.recalled = None;
                self.interruption = None;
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
                let prompt = if task.steps.is_empty() {
                    "继续回答上一条中断的用户请求，请先核对当前进度。"
                } else {
                    "继续之前中断的任务。先用只读方式核对已有结果。已完成或结果未知的写入和命令不要重做，无法确认时先向我说明。"
                };
                if let Err(error) = self.send(rpc, prompt).await {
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

    pub(super) async fn resume_after_paint(&mut self, rpc: &mut Rpc) -> bool {
        if self
            .interruption
            .as_ref()
            .and_then(|p| p.automatic)
            .is_none_or(|t| t.elapsed() < Duration::from_secs(2))
            || self.overlay_open()
            || self.events.active()
            || !self.draft.text.is_empty()
            || self.exit.is_some()
        {
            return false;
        }
        if let Err(error) = self.recover_task(rpc, "continue").await {
            self.feed.note(true, error);
        }
        true
    }
}

fn describe(task: &InterruptedTask) -> String {
    let mut text = String::from("上次在这里中断。尚未重新发送。");
    if task.steps.is_empty() {
        text.push_str("没有记录到工具执行。");
    }
    for step in task.steps.iter().take(12) {
        let label = match step.state {
            InterruptedState::Completed => "已有成功回执",
            InterruptedState::Failed => "工具报错",
            InterruptedState::Unknown => "结果未知，请核对",
        };
        let name = step
            .tool
            .chars()
            .filter(|c| !c.is_control())
            .take(60)
            .collect::<String>();
        text.push_str(&format!("\n{name} · {label}"));
    }
    if task.steps.len() > 12 {
        text.push_str(&format!(
            "\n还有 {} 步，请查看原对话。",
            task.steps.len() - 12
        ));
    }
    text.push_str("\n/recover continue 继续 · /recover restart 取回草稿 · /recover discard 不用了");
    text
}
