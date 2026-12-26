//! On-demand local recall review before an ordinary terminal prompt.

use super::*;
use kiana_session::memory_admin::summary_attachment_note;
use kiana_session::memory_wiring::RecallPreview;

impl Ui {
    pub(super) async fn memory_preview(&mut self, rpc: &mut Rpc, args: &str) -> Result<(), String> {
        self.idle()?;
        let preview = match args {
            "cancel" => {
                self.session.discard_memory_preview();
                self.feed.note(false, "已放弃记忆预览，本轮消息未发送。");
                return Ok(());
            }
            "send" => {
                if !self.images.is_empty() || !self.references.is_empty() {
                    return Err("记忆预览用于纯文本消息。请先移除待发送的附件。".into());
                }
                let prompt = self.session.confirm_memory_preview()?;
                let result = self.send(rpc, &prompt).await;
                if result.is_err() {
                    self.session.discard_memory_preview();
                }
                return result;
            }
            text if text.starts_with("start ") => {
                let prompt = text["start ".len()..].trim();
                if prompt.starts_with('/') {
                    return Err("记忆预览仅接受普通消息。".into());
                }
                self.session.prepare_memory_preview(prompt).await?
            }
            "" => return Err("用 /memory preview start 消息 打开本地预览。".into()),
            edit => self.session.edit_memory_preview(edit)?,
        };
        self.feed.note(false, preview_text(preview));
        Ok(())
    }
}

fn preview_text(preview: RecallPreview) -> String {
    use std::fmt::Write;
    let attached = preview.include_summary && preview.summary_count > 0;
    let mut summary = format!(
        "普通摘要：{}（{} 份）",
        if attached { "随附" } else { "不随附" },
        preview.summary_count
    );
    if !preview.include_summary {
        summary.push_str(" · 本轮已手动关闭附加");
    }
    let mut notes = Vec::new();
    for (scope, state) in &preview.summary_states {
        if let Some(note) = summary_attachment_note(*scope, *state) {
            if !notes.contains(&note) {
                notes.push(note);
            }
        }
    }
    if !notes.is_empty() {
        summary.push_str(" · ");
        summary.push_str(&notes.join(" "));
    } else if preview.include_summary && !attached {
        summary.push_str(" · 尚未生成总览。");
    }
    let mut text = format!("本轮记忆预览 · 本地选择，不调用模型\n{summary}\n");
    for (index, item) in preview.choices.iter().enumerate() {
        let status = if preview.kept.contains(&index) {
            "随附"
        } else if item.selected {
            "未纳入"
        } else {
            "可补入"
        };
        let title = kiana_session_core::work_protocol::sanitize::sanitize_text(&item.title, &[]);
        let _ = writeln!(
            text,
            "{}. {} · {} · {}",
            index + 1,
            status,
            item.layer,
            title
        );
    }
    text.push_str("使用 /memory preview add 或 remove 加编号、summary on/off 或 clear。用 /memory preview send 确认后才发送，cancel 放弃。已有对话内容仍可用。");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_memory::{MemoryScope, SummaryAttachment};

    fn preview(
        include_summary: bool,
        summary_count: usize,
        summary_states: Vec<(MemoryScope, SummaryAttachment)>,
    ) -> RecallPreview {
        RecallPreview {
            choices: Vec::new(),
            summary_count,
            include_summary,
            summary_states,
            kept: Vec::new(),
        }
    }

    #[test]
    fn preview_text_explains_paused_summary_without_claiming_sent() {
        let text = preview_text(preview(
            true,
            0,
            vec![(MemoryScope::Project, SummaryAttachment::PreferenceScope)],
        ));
        assert!(text.contains("普通摘要：不随附（0 份）"), "{text}");
        assert!(
            text.contains("本项目有按场景使用的偏好，整份摘要暂停附加。单条记忆仍按本轮请求选择。"),
            "{text}"
        );
        assert!(!text.contains("已发送"), "{text}");
    }

    #[test]
    fn preview_text_distinguishes_manual_off_and_other_pause_reasons() {
        let off = preview_text(preview(
            false,
            1,
            vec![(MemoryScope::Project, SummaryAttachment::Attached)],
        ));
        assert!(off.contains("普通摘要：不随附（1 份）"), "{off}");
        assert!(off.contains("本轮已手动关闭附加"), "{off}");
        assert!(!off.contains("已发送"), "{off}");

        let stale = preview_text(preview(
            true,
            0,
            vec![(MemoryScope::Project, SummaryAttachment::StaleReferences)],
        ));
        assert!(stale.contains("来源引用已过期或失效"), "{stale}");
        assert!(!stale.contains("已发送"), "{stale}");

        let missing = preview_text(preview(
            true,
            0,
            vec![(MemoryScope::Project, SummaryAttachment::NotGenerated)],
        ));
        assert!(missing.contains("尚未生成总览。"), "{missing}");
        assert!(!missing.contains("已发送"), "{missing}");
    }
}
