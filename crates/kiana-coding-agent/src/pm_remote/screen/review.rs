//! Review card rows and actions for the terminal PM screen.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ReviewChoice {
    Open,
    Accept,
    Rework,
    Cancel,
}

pub(super) fn details(task: &Value) -> String {
    let mut lines = vec![format!(
        "工单 {} · 项目 {} · 设备 {}",
        val(task, "taskId"),
        val(task, "project"),
        val(task, "device")
    )];
    let receipt = &task["receipt"];
    let conclusion = match receipt["checks"].as_str() {
        Some("passed") => "通过",
        Some("failed") => "未通过",
        Some("unverified") => "未验证",
        _ => "未收到执行回执",
    };
    lines.push(format!("执行端结论：{conclusion}"));
    match (task["reasonCode"].as_str(), task["reason"].as_str()) {
        (Some(code), Some(label)) => lines.push(format!("原因类别：{label}（{code}）")),
        (Some(code), None) => lines.push(format!("原因类别：{code}")),
        (None, Some(label)) => lines.push(format!("原因类别：{label}")),
        (None, None) => lines.push("原因类别：未记录".into()),
    }
    let criteria = array(task, "acceptanceCriteria");
    let results = receipt["checkResults"].as_array();
    lines.push("验收条件：".into());
    if criteria.is_empty() {
        lines.push("  （无）".into());
    }
    for (index, criterion) in criteria.iter().enumerate() {
        let status = results
            .filter(|rows| rows.len() == criteria.len())
            .and_then(|rows| rows.get(index))
            .and_then(|row| row["status"].as_str());
        let label = match status {
            Some("passed") => "通过",
            Some("failed") => "未通过",
            Some("unverified") => "未验证",
            _ => "未验证",
        };
        lines.push(format!(
            "  {}. {} · {label}",
            index + 1,
            criterion.as_str().unwrap_or("")
        ));
    }
    if let Some(parent) = task["reworkOf"].as_str() {
        lines.push(format!("返工自：{parent}"));
    }
    lines.push("执行端离线或已撤销时仍可验收，会注明「执行结果未在设备上复查」。".into());
    lines.join("\n")
}

pub(super) fn rows(view: &Value, id: &str) -> Vec<Row> {
    let Some(task) = array(view, "tickets")
        .iter()
        .find(|task| task["taskId"] == id)
    else {
        return Vec::new();
    };
    if task["state"] != "needs_review" || !task["manualReview"].is_null() {
        return Vec::new();
    }
    let body = details(task);
    [
        (
            "通过（人工验收）",
            ReviewChoice::Accept,
            "确认通过，记录为已验收（人工）。",
        ),
        (
            "退回返工（输入返工要求）",
            ReviewChoice::Rework,
            "退回并生成关联返工单，派回原设备。",
        ),
        ("取消", ReviewChoice::Cancel, "关闭核对卡，不做决定。"),
    ]
    .into_iter()
    .map(|(title, choice, hint)| Row {
        title: title.into(),
        details: format!("{body}\n\n{title}：{hint}"),
        action: None,
        criteria_for: None,
        review: Some((id.to_owned(), choice)),
    })
    .collect()
}

pub(super) fn submitted_notice(action: &Action) -> Option<String> {
    match action {
        Action::Review {
            decision: ReviewDecision::Accept,
            ..
        } => Some("已验收（人工）".into()),
        Action::Review {
            decision: ReviewDecision::Rework,
            ..
        } => Some("已退回返工，已生成返工单".into()),
        _ => None,
    }
}

impl Ui {
    pub(super) fn choose_review(
        &mut self,
        task_id: String,
        choice: ReviewChoice,
    ) -> Option<Action> {
        match choice {
            ReviewChoice::Open => {
                self.review_for = Some(task_id);
                self.selected = 0;
                self.confirm = None;
                self.notice.clear();
            }
            ReviewChoice::Accept => {
                self.review_for = None;
                self.selected = 0;
                self.confirm = None;
                self.notice.clear();
                return serde_json::from_value(json!({
                    "type":"review","taskId":task_id,"decision":"accept","confirmed":true
                }))
                .ok();
            }
            ReviewChoice::Rework => {
                self.select_page(0);
                self.notice =
                    format!("正在为 {task_id} 输入返工要求（一句话），按 Enter 后确认退回");
                self.pending_rework_for = Some(task_id);
            }
            ReviewChoice::Cancel => {
                self.review_for = None;
                self.selected = 0;
                self.confirm = None;
                self.notice.clear();
            }
        }
        None
    }

    pub(super) fn rework_activate(&mut self) -> Option<Action> {
        let task_id = self.pending_rework_for.clone()?;
        let reason = self.draft.text.trim();
        if reason.is_empty() {
            self.notice = "请输入一句返工要求。".into();
            return None;
        }
        if reason.len() > 512 {
            self.notice = "返工要求不能超过 512 字节。".into();
            return None;
        }
        serde_json::from_value(json!({
            "type":"review","taskId":task_id,"decision":"rework",
            "reason":reason,"confirmed":true
        }))
        .ok()
    }
}
