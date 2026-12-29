//! Approval rows bind the exact instance displayed to the user.
use super::*;

pub(super) fn rows(task: &Value, id: &str, title: &str) -> Vec<Row> {
    let mut items = Vec::new();
    for card in array(task, "approvals") {
        let request = val(card, "requestId");
        let blocked = card["instanceId"].as_str().is_none_or(str::is_empty)
            || array(task, "pendingApprovals")
                .iter()
                .any(|p| p["requestId"] == request)
            || array(task, "uncertainApprovals")
                .iter()
                .any(|id| id == request);
        if blocked {
            items.push(Row {
                title: "审批状态未知".into(),
                details: format!("{title} · {request}：请在执行设备核对。"),
                action: None,
                criteria_for: None,
                review: None,
            });
            continue;
        }
        items.push(Row {
            title: "拒绝并说明".into(),
            details: format!("{title} · {request}：请使用命令行 deny 并填写理由，或在手机上处理。"),
            action: None,
            criteria_for: None,
            review: None,
        });
        let details = format!(
            "{} · {} · {}\n{}",
            title,
            val(card, "tool"),
            val(card, "reason"),
            val(card, "summary")
        );
        for (label, decision, available) in [
            ("允许一次", "once", card["allowOnce"] == true),
            ("本次派工允许", "ticket", card["allowTicket"] == true),
            ("拒绝", "deny", false),
        ] {
            if available {
                items.push(Row{title:format!("{label} · {}",val(card,"tool")),details:details.clone(),
                        action:Some(json!({"type":"decide","taskId":id,"requestId":card["requestId"],"instanceId":card["instanceId"],"decision":decision,"confirmed":true})), criteria_for:None, review:None});
            }
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_rows_bind_displayed_instance_and_hide_unknown_decisions() {
        let mut view = json!({"tickets":[{"taskId":"t","state":"running","objective":"task","approvals":[{"requestId":"r","instanceId":"i","tool":"read","summary":"s","reason":"requested","allowOnce":true,"allowTicket":false}]}]});
        let choices = super::super::rows(&view, 2);
        let action = choices.iter().find_map(|row| row.action.as_ref()).unwrap();
        assert_eq!(action["instanceId"], "i");
        view["tickets"][0]["pendingApprovals"] = json!([{"requestId":"r"}]);
        assert!(
            super::super::rows(&view, 2)
                .iter()
                .all(|row| row.action.is_none())
        );
        view["tickets"][0]["pendingApprovals"] = json!([]);
        view["tickets"][0]["approvals"][0]["instanceId"] = Value::Null;
        assert!(
            super::super::rows(&view, 2)
                .iter()
                .all(|row| row.action.is_none())
        );
    }
}
