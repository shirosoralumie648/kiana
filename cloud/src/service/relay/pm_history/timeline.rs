use super::*;

pub(super) fn append(
    db: &D1Database,
    desk: &str,
    revision: u64,
    previous: Option<&Ticket>,
    next: &Ticket,
    batch: &mut Vec<worker::D1PreparedStatement>,
) -> Api<()> {
    let mut events: Vec<(&str, Option<String>, Option<String>)> = Vec::new();
    if let Some(previous) = previous {
        if previous.device != next.device {
            events.push(("assigned", None, next.device.clone()));
        }
        if previous.state != next.state {
            events.push((
                "state_changed",
                json!(next.state).as_str().map(str::to_owned),
                next.device.clone(),
            ));
        }
        if previous.ticket_id.is_none() && next.ticket_id.is_some() {
            events.push(("execution_acknowledged", None, next.device.clone()));
        }
        if json_text(&previous.approvals) != json_text(&next.approvals) {
            events.push(("approval_changed", None, next.device.clone()));
        }
        if json_text(&previous.receipt) != json_text(&next.receipt) {
            events.push(("receipt_recorded", None, next.device.clone()));
        }
        if json_text(&previous.late_result) != json_text(&next.late_result) {
            events.push(("late_result", None, next.device.clone()));
        }
        if previous.manual_review != next.manual_review
            && let Some(review) = &next.manual_review
        {
            let source = match review.actor_kind.as_str() {
                "browser" => format!("{} · 网页", review.actor),
                _ => match review.actor_device.as_deref() {
                    Some(device) => format!("{} · 设备 {device}", review.actor),
                    None => format!("{} · 设备", review.actor),
                },
            };
            let mut detail = match review.decision {
                kiana_pm_core::ReviewDecision::Accept => {
                    format!("人工验收通过（{source}）")
                }
                kiana_pm_core::ReviewDecision::Rework => format!(
                    "退回返工（{source}）：{}",
                    review.reason.as_deref().unwrap_or("")
                ),
            };
            if let Some(child) = review.rework_task_id.as_deref() {
                detail.push_str(&format!("；返工单 {child}"));
            }
            if !review.executor_checked {
                detail.push_str("；执行结果未在设备上复查");
            }
            events.push((
                "manual_review",
                Some(detail),
                review.actor_device.clone(),
            ));
        }
    } else {
        events.push((
            "created",
            json!(next.state).as_str().map(str::to_owned),
            next.device.clone(),
        ));
        if next.device.is_some() {
            events.push(("assigned", None, next.device.clone()));
        }
    }
    for (kind, detail, device) in events {
        let nullable = |value: Option<&str>| value.map_or(wasm_bindgen::JsValue::NULL, Into::into);
        batch.push(stmt(
            db,
            "INSERT OR IGNORE INTO pm_console_timeline
            (desk,task_id,revision,at,kind,device,detail) VALUES(?,?,?,?,?,?,?)",
            &[
                desk.into(),
                next.task_id.as_str().into(),
                ms(revision),
                ms(next.updated_at),
                kind.into(),
                nullable(device.as_deref()),
                nullable(detail.as_deref()),
            ],
        )?);
    }
    Ok(())
}

pub(in crate::service::relay) struct ApprovalDecision<'a> {
    pub task_id: &'a str,
    pub request_id: &'a str,
    pub actor_kind: &'static str,
    pub actor_device: Option<&'a str>,
    pub executor_device: Option<&'a str>,
    pub tool: &'a str,
    pub outcome: &'a str,
    pub at: u64,
}

impl Account {
    pub(in crate::service::relay) async fn append_pm_approval_decision(
        &self,
        decision: ApprovalDecision<'_>,
    ) -> Api<()> {
        let nullable = |value: Option<&str>| value.map_or(wasm_bindgen::JsValue::NULL, Into::into);
        run(&self.env.d1("DB")?, "INSERT OR IGNORE INTO pm_console_approval_decisions
            (desk,task_id,request_id,decided_at,actor_kind,actor_device,executor_device,tool,outcome)
            VALUES(?,?,?,?,?,?,?,?,?)", &[
            self.history_namespace().into(), decision.task_id.into(), decision.request_id.into(), ms(decision.at),
            decision.actor_kind.into(), nullable(decision.actor_device), nullable(decision.executor_device),
            decision.tool.into(), decision.outcome.into(),
        ]).await?;
        self.changed();
        Ok(())
    }
}
