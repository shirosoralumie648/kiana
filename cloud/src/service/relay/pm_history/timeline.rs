use super::*;

pub(super) fn append(
    db: &D1Database,
    desk: &str,
    revision: u64,
    previous: Option<&Ticket>,
    next: &Ticket,
    batch: &mut Vec<worker::D1PreparedStatement>,
) -> Api<()> {
    let mut events = Vec::new();
    if let Some(previous) = previous {
        if previous.device != next.device {
            events.push(("assigned", None));
        }
        if previous.state != next.state {
            events.push((
                "state_changed",
                json!(next.state).as_str().map(str::to_owned),
            ));
        }
        if previous.ticket_id.is_none() && next.ticket_id.is_some() {
            events.push(("execution_acknowledged", None));
        }
        if json_text(&previous.approvals) != json_text(&next.approvals) {
            events.push(("approval_changed", None));
        }
        if json_text(&previous.receipt) != json_text(&next.receipt) {
            events.push(("receipt_recorded", None));
        }
        if json_text(&previous.late_result) != json_text(&next.late_result) {
            events.push(("late_result", None));
        }
    } else {
        events.push(("created", json!(next.state).as_str().map(str::to_owned)));
        if next.device.is_some() {
            events.push(("assigned", None));
        }
    }
    for (kind, detail) in events {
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
                nullable(next.device.as_deref()),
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
