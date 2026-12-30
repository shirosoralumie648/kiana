//! Explicit local feedback form. No Work identity is inferred from prose.
use super::*;

fn delivery_summary(preview: &Value) -> String {
    let objective = preview["objective"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .unwrap_or("未知");
    let completed = preview["finishedAtMs"]
        .as_u64()
        .filter(|at| *at > 0)
        .map(kiana_session::personal_home::progress::time)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "未知".into());
    let status = match preview["terminalStatus"].as_str() {
        Some("success") => "执行完成",
        Some("failed") => "执行失败",
        Some("cancelled") => "已取消",
        Some("timed_out") => "超时",
        _ => "未知",
    };
    let verdict = match preview["acceptanceVerdict"].as_str() {
        Some("accepted" | "passed") => "通过",
        Some("rejected" | "failed") => "未通过",
        _ => "未知",
    };
    let age = if preview["isOldDraft"] == true {
        "已有较新的运行"
    } else {
        "目前没有较新的终态运行"
    };
    format!(
        "当前 Work 目标：{objective}\n完成时间：{completed}\n运行：{status}；验收：{verdict}\n版本状态：{age}"
    )
}

#[derive(Default)]
pub(super) struct ReviewGate {
    needs_paint: bool,
    painted_size: Option<(usize, usize)>,
    rendered: bool,
}
impl ReviewGate {
    fn reset(&mut self) {
        self.needs_paint = true;
        self.painted_size = None;
    }
    fn check_size(&mut self, size: (usize, usize)) {
        if self.painted_size != Some(size) {
            self.needs_paint = true;
        }
    }
    fn prepare_frame(&mut self, size: (usize, usize), offset: &mut usize) {
        // A resize event can paint a frame without delivering any key first.
        // A line number from the previous wrapping is no longer meaningful.
        if self.painted_size != Some(size) {
            *offset = 0;
            self.needs_paint = true;
        }
    }
    fn painted(&mut self, size: (usize, usize)) {
        self.painted_size = Some(size);
        self.needs_paint = false;
    }
    fn scroll(&mut self, offset: &mut usize, max: usize, down: bool) {
        if !self.needs_paint {
            *offset = if down {
                offset.saturating_add(1).min(max)
            } else {
                offset.saturating_sub(1)
            };
            self.needs_paint = true;
        }
    }
    fn may_confirm(&self, offset: usize, max: usize) -> bool {
        !self.needs_paint && offset >= max
    }
}

impl Ui {
    pub(super) fn form_hints(&self) -> &'static str {
        self.form
            .as_ref()
            .and_then(Form::usage_hints)
            .unwrap_or("Enter 下一项或保存   Ctrl+S 保存   Esc 放弃   ↑↓ 切换字段")
    }
    pub(super) fn show_usage_review_frame(
        &mut self,
        screen: &mut Screen,
        cols: usize,
        rows: usize,
    ) -> bool {
        if self.form.as_ref().and_then(Form::desk_review).is_some() {
            self.handoff
                .usage_review_gate
                .prepare_frame((cols, rows), &mut self.offset);
        }
        let changed = screen.show(self.render(cols, rows, screen.mouse_enabled()));
        self.finish_usage_review_paint((cols, rows), screen.active());
        changed
    }
    pub(super) fn usage_review_check_size(&mut self, size: (usize, usize)) {
        if let Some(form) = self.form.as_mut() {
            form.check_agenda_size(size);
        }
        if self.form.as_ref().is_some_and(Form::usage_reviewing) {
            self.handoff.usage_review_gate.check_size(size);
        }
    }
    pub(super) fn prepare_usage_review(&mut self, width: usize, height: usize) {
        if let Some(form) = &self.form
            && form.usage_reviewing()
        {
            if form.desk_review().is_some() && (width < 24 || height < 2) {
                self.handoff.usage_review_gate.reset();
                self.max_offset = usize::MAX;
                self.offset = 0;
                return;
            }
            self.max_offset = if height == 0 {
                usize::MAX
            } else {
                crate::terminal_ui::style::wrap(&form.usage_review_text(), width)
                    .len()
                    .saturating_sub(height)
            };
            self.offset = self.offset.min(self.max_offset);
            self.handoff.usage_review_gate.rendered = true;
        }
    }
    pub(super) fn finish_usage_review_paint(&mut self, size: (usize, usize), active: bool) {
        if let Some(form) = self.form.as_mut() {
            form.finish_agenda_paint(size, active);
        }
        let gate = &mut self.handoff.usage_review_gate;
        if gate.rendered && active {
            gate.painted(size);
        } else if self.form.as_ref().is_some_and(Form::usage_reviewing) {
            gate.needs_paint = true;
        }
        gate.rendered = false;
    }
    pub(super) async fn review_desk_delivery(&mut self, id: &str) -> Result<()> {
        let review =
            kiana_session::personal_home::portfolio::DeskConfirmation::review(&self.session, id)
                .await?;
        self.offset = 0;
        self.handoff.usage_review_gate.reset();
        self.form = Some(Form::desk_confirmation(review));
        Ok(())
    }

    pub(super) async fn form_key(&mut self, key: &str) -> Result<()> {
        if let Some(review) = self.form.as_ref().and_then(Form::desk_review) {
            if matches_key(key, "escape") {
                self.form = None;
                self.offset = 0;
            } else if matches_key(key, "down") || matches_key(key, "up") {
                self.handoff.usage_review_gate.scroll(
                    &mut self.offset,
                    self.max_offset,
                    matches_key(key, "down"),
                );
            } else if matches_key(key, "enter") {
                if !self
                    .handoff
                    .usage_review_gate
                    .may_confirm(self.offset, self.max_offset)
                {
                    return Err("请先向下查看全部禁止事项和收下说明，窗口过小时请放大。".into());
                }
                let review = review.clone();
                self.form = None;
                self.offset = 0;
                review.confirm(&self.session).await?;
                self.refresh()?;
                self.message = "由你确认收下。项目尚未验收，后续依赖仍需等待。".into();
            }
            Ok(())
        } else if self.form.as_ref().is_some_and(Form::is_usage_feedback) {
            self.usage_feedback_key(key).await
        } else {
            self.form_key_plain(key)
        }
    }
    async fn usage_preview(&self, uid: &str, run: &str) -> Result<Value> {
        let request = serde_json::json!({"runId": run});
        let args = format!(
            "run-annotate {uid} usage-ui-preview {}",
            kiana_json::stringify_native(&request)
        );
        let reply = kiana_session::panel_commands::execute_work(&self.session, &args)
            .await
            .map_err(|_| "无法核对交付；请在原 Work 的所属会话重试。".to_owned())?;
        kiana_json::parse_native(&reply).map_err(|_| "无法读取交付预览。".to_owned())
    }

    pub(super) async fn open_usage_feedback(&mut self, ticket: &str, value: &Value) -> Result<()> {
        let (uid, run) = handoff::feedback_target(value).ok_or("这份交付缺少可核对的身份。")?;
        let preview = self.usage_preview(uid, run).await?;
        let digest = preview["previewDigest"]
            .as_str()
            .ok_or("无法读取交付预览。")?;
        let newer = preview["newerRunId"].as_str().map(str::to_owned);
        let mut form = self
            .handoff
            .usage_feedback_drafts
            .remove(ticket)
            .unwrap_or_else(|| Form::usage_feedback(ticket, uid, run, digest, newer.clone()));
        if form
            .usage_identity()
            .is_none_or(|(_, old_uid, old_run, _)| old_uid != uid || old_run != run)
        {
            // Retain a draft for its original delivery; do not silently retarget it.
            self.handoff
                .usage_feedback_drafts
                .insert(ticket.to_owned(), form);
            return Err("交付已变化；原草稿仍保留，请回到原交付核对。".into());
        }
        let changed = form.usage_base_digest().is_some_and(|old| old != digest);
        form.usage_set_preview(digest.to_owned(), newer);
        self.form = Some(form);
        if changed {
            self.message = "交付状态已变化，请重新核对草稿。".into();
        }
        Ok(())
    }

    pub(super) async fn usage_feedback_key(&mut self, key: &str) -> Result<()> {
        let is = |name| matches_key(key, name);
        let form = self.form.as_ref().ok_or("反馈草稿不可用。")?;
        let (ticket, uid, run, newer) = form.usage_identity().ok_or("反馈草稿不可用。")?;
        let (ticket, uid, run, newer) = (
            ticket.to_owned(),
            uid.to_owned(),
            run.to_owned(),
            newer.map(str::to_owned),
        );
        if form.usage_reviewing() {
            if is("escape") {
                self.form
                    .as_mut()
                    .ok_or("反馈草稿不可用。")?
                    .usage_resume_edit();
                self.offset = 0;
            } else if is("down") || is("up") {
                self.handoff.usage_review_gate.scroll(
                    &mut self.offset,
                    self.max_offset,
                    is("down"),
                );
            } else if is("enter") || is("ctrl+s") {
                if !self
                    .handoff
                    .usage_review_gate
                    .may_confirm(self.offset, self.max_offset)
                {
                    return Err("请先向下查看完整反馈。".into());
                }
                let request = form.usage_request().ok_or("反馈草稿不可用。")?;
                let args = format!(
                    "run-annotate {uid} usage-ui-confirm {}",
                    kiana_json::stringify_native(&request)
                );
                match kiana_session::panel_commands::execute_work(&self.session, &args).await {
                    Ok(_) => {
                        self.handoff.usage_feedback_drafts.remove(&ticket);
                        self.form = None;
                        self.offset = 0;
                        self.message = "反馈已保存。".into();
                    }
                    Err(_) => {
                        if let Some(form) = self.form.as_mut() {
                            form.usage_resume_edit();
                        }
                        self.offset = 0;
                        return Err("提交未完成：反馈可能已记录，请重新核对后重试。".into());
                    }
                }
            }
            return Ok(());
        }
        if is("escape") {
            let draft = self.form.take().ok_or("反馈草稿不可用。")?;
            self.handoff.usage_feedback_drafts.insert(ticket, draft);
            self.message = "未保存反馈；草稿已保留。".into();
            return Ok(());
        }
        if is("ctrl+s") || is("enter") && form.at + 1 == form.fields.len() {
            let selected = form.usage_selected_run().to_owned();
            let original = self.usage_preview(&uid, &run).await?;
            let updated = original["newerRunId"].as_str().map(str::to_owned);
            let original_digest = original["previewDigest"]
                .as_str()
                .ok_or("无法读取交付预览。")?
                .to_owned();
            if updated != newer || form.usage_base_digest() != Some(original_digest.as_str()) {
                self.form
                    .as_mut()
                    .ok_or("反馈草稿不可用。")?
                    .usage_set_preview(original_digest, updated);
                return Err("交付版本已变化，请重新选择要反馈的一版。".into());
            }
            let preview = if selected == run {
                original
            } else {
                self.usage_preview(&uid, &selected).await?
            };
            if selected != run && preview["isOldDraft"] == true {
                return Err("所选版本已有更新，请重新打开反馈并选择。".into());
            }
            let digest = preview["previewDigest"]
                .as_str()
                .ok_or("无法读取交付预览。")?
                .to_owned();
            let summary = delivery_summary(&preview);
            self.form
                .as_mut()
                .ok_or("反馈草稿不可用。")?
                .usage_start_review(digest, summary)?;
            self.offset = 0;
            self.max_offset = usize::MAX;
            self.handoff.usage_review_gate.reset();
            return Ok(());
        }
        self.form_key_plain(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_cannot_skip_unpainted_rows_or_confirm_after_resize() {
        let mut gate = ReviewGate::default();
        let mut offset = 0;
        gate.reset();
        gate.scroll(&mut offset, 2, true);
        assert_eq!(offset, 0);
        assert!(!gate.may_confirm(offset, 2));
        gate.painted((80, 24));
        gate.scroll(&mut offset, 2, true);
        gate.scroll(&mut offset, 2, true); // Same batch, before repaint.
        assert_eq!(offset, 1);
        assert!(!gate.may_confirm(offset, 2));
        gate.painted((80, 24));
        gate.scroll(&mut offset, 2, true);
        assert!(!gate.may_confirm(offset, 2));
        gate.painted((80, 24));
        assert!(gate.may_confirm(offset, 2));
        gate.check_size((40, 12));
        assert!(!gate.may_confirm(offset, 2));
    }

    #[test]
    fn resize_without_input_cannot_skip_rewrapped_lines() {
        let mut gate = ReviewGate::default();
        gate.painted((36, 12));
        let mut offset = 8;
        assert!(!gate.may_confirm(offset, 15));
        gate.prepare_frame((102, 12), &mut offset);
        assert_eq!(offset, 0);
        assert!(!gate.may_confirm(offset, 0));
        gate.painted((102, 12));
        assert!(!gate.may_confirm(offset, 2));
        for line in 1..=2 {
            gate.scroll(&mut offset, 2, true);
            gate.prepare_frame((102, 12), &mut offset);
            assert_eq!(offset, line);
            assert!(!gate.may_confirm(offset, 2));
            gate.painted((102, 12));
        }
        assert!(gate.may_confirm(offset, 2));
    }

    #[test]
    fn same_time_and_status_still_identify_old_and_latest_choices() {
        let mut old = serde_json::json!({"objective":"报表","finishedAtMs":1000,"terminalStatus":"success","acceptanceVerdict":null,"isOldDraft":true});
        let old_summary = delivery_summary(&old);
        old["isOldDraft"] = serde_json::json!(false);
        let latest_summary = delivery_summary(&old);
        assert!(old_summary.contains("已有较新的运行"));
        assert!(latest_summary.contains("没有较新的终态运行"));
        assert!(old_summary.contains("当前 Work 目标：报表"));
        assert_ne!(old_summary, latest_summary);
    }
}
