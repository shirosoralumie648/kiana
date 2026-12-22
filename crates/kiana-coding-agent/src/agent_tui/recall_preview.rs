//! On-demand local recall review before an ordinary terminal prompt.

use super::*;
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
    let mut text = format!(
        "本轮记忆预览 · 本地选择，不调用模型\n普通摘要：{}（{} 份）\n",
        if preview.include_summary {
            "随附"
        } else {
            "不随附"
        },
        preview.summary_count
    );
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
