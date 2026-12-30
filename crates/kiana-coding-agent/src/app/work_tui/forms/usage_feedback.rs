use super::*;

use kiana_session::personal_home::portfolio::DeskConfirmation;

impl Form {
    pub(in crate::app::work_tui) fn desk_confirmation(review: DeskConfirmation) -> Self {
        Self::new(
            "核对并收下",
            "仅在个人工作台确认",
            vec![Field::choices(
                "确认",
                "no",
                vec![("no".into(), "核对中".into())],
            )],
            Edit::DeskConfirmation(Box::new(review)),
            None,
        )
    }

    pub(in crate::app::work_tui) fn desk_review(&self) -> Option<&DeskConfirmation> {
        match &self.edit {
            Edit::DeskConfirmation(review) => Some(review),
            _ => None,
        }
    }
    pub(in crate::app::work_tui) fn usage_feedback(
        ticket: &str,
        uid: &str,
        run: &str,
        digest: &str,
        newer: Option<String>,
    ) -> Self {
        let mut choices = vec![(run.to_owned(), "这份交付".to_owned())];
        if let Some(new) = &newer {
            choices.push((new.clone(), "较新的运行（验收状态待核对）".to_owned()));
        }
        Self::new(
            "反馈实际使用问题",
            if newer.is_some() {
                "已有较新的运行（验收状态待核对），请选择要反馈哪一版。填写后核对，Esc 暂存草稿。"
            } else {
                "填写后核对，Esc 暂存草稿。左右键选择，粘贴可输入多行。"
            },
            vec![
                Field::choices(
                    "问题类型",
                    "delivery_defect",
                    vec![
                        ("delivery_defect".into(), "做错了".into()),
                        ("requirement_change".into(), "要求变了".into()),
                    ],
                ),
                Field::text("本来想要", ""),
                Field::text("实际情况", ""),
                Field::choices(
                    "后续处理",
                    "record_only",
                    vec![
                        ("record_only".into(), "只记录".into()),
                        ("request_rework".into(), "请求返工".into()),
                    ],
                ),
                Field::choices("交付版本", run, choices),
            ],
            Edit::UsageFeedback {
                ticket: ticket.into(),
                uid: uid.into(),
                run: run.into(),
                digest: digest.into(),
                base_digest: digest.into(),
                review_delivery: String::new(),
                newer,
                review: false,
            },
            None,
        )
    }
    pub(in crate::app::work_tui) fn is_usage_feedback(&self) -> bool {
        matches!(self.edit, Edit::UsageFeedback { .. })
    }
    pub(in crate::app::work_tui) fn usage_hints(&self) -> Option<&'static str> {
        if self.desk_review().is_some() {
            Some("↑↓ 查看全文   Enter 确认收下   Esc 取消")
        } else if self.usage_reviewing() {
            Some("↑↓ 查看全文   Enter 确认   Esc 修改")
        } else if self.is_usage_feedback() {
            Some("Enter 下一项   Ctrl+S 核对   Esc 保留草稿   ←→ 选择")
        } else {
            None
        }
    }
    pub(in crate::app::work_tui) fn usage_reviewing(&self) -> bool {
        matches!(
            self.edit,
            Edit::UsageFeedback { review: true, .. } | Edit::DeskConfirmation(_)
        )
    }
    pub(in crate::app::work_tui) fn usage_identity(
        &self,
    ) -> Option<(&str, &str, &str, Option<&str>)> {
        match &self.edit {
            Edit::UsageFeedback {
                ticket,
                uid,
                run,
                newer,
                ..
            } => Some((ticket, uid, run, newer.as_deref())),
            _ => None,
        }
    }
    pub(in crate::app::work_tui) fn usage_base_digest(&self) -> Option<&str> {
        match &self.edit {
            Edit::UsageFeedback { base_digest, .. } => Some(base_digest),
            _ => None,
        }
    }
    pub(in crate::app::work_tui) fn usage_selected_run(&self) -> &str {
        &self.fields[4].input.text
    }
    pub(in crate::app::work_tui) fn usage_set_preview(
        &mut self,
        digest: String,
        newer: Option<String>,
    ) {
        if let Edit::UsageFeedback {
            run,
            digest: old,
            base_digest,
            newer: prior,
            review,
            ..
        } = &mut self.edit
        {
            *old = digest.clone();
            *base_digest = digest;
            *review = false;
            if *prior != newer {
                let mut choices = vec![(run.clone(), "这份交付".into())];
                if let Some(new) = &newer {
                    choices.push((new.clone(), "较新的运行（验收状态待核对）".into()));
                }
                self.fields[4] = Field::choices("交付版本", run, choices);
                *prior = newer;
            }
        }
    }
    pub(in crate::app::work_tui) fn usage_start_review(
        &mut self,
        digest: String,
        delivery: String,
    ) -> Result<()> {
        for index in [1, 2] {
            let value = &self.fields[index].input.text;
            if value.trim().is_empty() || value.chars().count() > 2048 {
                return Err("请填写预期和实际情况，每项最多 2048 字。".into());
            }
        }
        if let Edit::UsageFeedback {
            digest: old,
            review_delivery,
            review,
            ..
        } = &mut self.edit
        {
            *old = digest;
            *review_delivery = delivery;
            *review = true;
        }
        Ok(())
    }
    pub(in crate::app::work_tui) fn usage_resume_edit(&mut self) {
        if let Edit::UsageFeedback { review, .. } = &mut self.edit {
            *review = false;
        }
    }
    pub(in crate::app::work_tui) fn usage_review_text(&self) -> String {
        if let Some(review) = self.desk_review() {
            return review.text().to_owned();
        }
        let clean = |s: &str| {
            let text: String = kiana_core::artifact_store::redact_secrets(s)
                .0
                .chars()
                .filter(|c| *c == '\n' || !c.is_control())
                .take(2048)
                .collect();
            kiana_core::artifact_store::redact_secrets(&text).0
        };
        let delivery = match &self.edit {
            Edit::UsageFeedback {
                review_delivery, ..
            } => review_delivery.as_str(),
            _ => "",
        };
        format!(
            "请向下查看完整反馈，Enter 确认保存，Esc 返回修改。\n{}\n类型：{}\n版本：{}\n预期：\n{}\n实际：\n{}\n处理：{}\n敏感信息会脱敏。",
            delivery,
            self.fields[0].label(),
            self.fields[4].label(),
            clean(&self.fields[1].input.text),
            clean(&self.fields[2].input.text),
            self.fields[3].label()
        )
    }
    pub(in crate::app::work_tui) fn usage_request(&self) -> Option<Value> {
        let Edit::UsageFeedback { digest, .. } = &self.edit else {
            return None;
        };
        Some(serde_json::json!({"previewDigest":digest,"feedback":{
            "runId": self.fields[4].input.text, "kind": self.fields[0].input.text,
            "expected": self.fields[1].input.text, "actual": self.fields[2].input.text,
            "handling": self.fields[3].input.text
        }}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_review_keeps_text_and_version_choice() {
        let mut form = Form::usage_feedback("ticket", "work", "old", "digest", Some("new".into()));
        form.fields[1].input = Editor::new("预期 \"列名\"\n第二行 🐱");
        form.fields[2].input = Editor::new("实际\n错了");
        form.fields[4].input = Editor::new("new");
        form.usage_start_review(
            "new-digest".into(),
            "目标：月报\n完成：周二\n运行：成功".into(),
        )
        .unwrap();
        assert!(
            form.usage_review_text()
                .contains("预期 \"列名\"\n第二行 🐱")
        );
        assert!(
            form.usage_review_text()
                .contains("目标：月报\n完成：周二\n运行：成功")
        );
        let request = form.usage_request().unwrap();
        assert_eq!(request["feedback"]["runId"], "new");
        assert_eq!(request["previewDigest"], "new-digest");
        form.usage_resume_edit();
        assert!(!form.usage_reviewing());
        assert_eq!(form.fields[1].input.text, "预期 \"列名\"\n第二行 🐱");
        form.usage_set_preview("changed".into(), Some("newer".into()));
        assert_eq!(form.usage_selected_run(), "old");
        assert_eq!(form.fields[2].input.text, "实际\n错了");
    }
}
