use super::*;

const PAGE: usize = 30;

fn query(req: &Request) -> Api<std::collections::BTreeMap<String, String>> {
    Ok(req.url()?.query_pairs().into_owned().collect())
}

fn number(query: &std::collections::BTreeMap<String, String>, key: &str, default: u64) -> Api<u64> {
    query
        .get(key)
        .map(|value| value.parse().map_err(|_| INVALID))
        .transpose()
        .map(|value| value.unwrap_or(default))
}

pub(super) async fn history(db: &D1Database, desk: &str, req: &Request, revision: u64) -> Api {
    let params = query(req)?;
    let start = number(&params, "from", 0)?;
    let end = number(&params, "to", now().saturating_add(1000))?;
    let cursor = number(&params, "before", 9_007_199_254_740_991)?;
    let ticket_updated = params.get("ticketBeforeUpdated");
    let ticket_id = params.get("ticketBeforeId");
    if ticket_updated.is_some() != ticket_id.is_some()
        || ticket_id.is_some_and(|id| !operation_id(id))
        || params.get("messages").is_some_and(|v| v != "0" && v != "1")
        || params.get("tickets").is_some_and(|v| v != "0" && v != "1")
    {
        return Err(INVALID);
    }
    let ticket_cursor = number(&params, "ticketBeforeUpdated", 9_007_199_254_740_991)?;
    let text = params.get("q").map_or("", String::as_str);
    let project = params.get("project").map_or("", String::as_str);
    let state = params.get("state").map_or("", String::as_str);
    let device = params.get("device").map_or("", String::as_str);
    if [
        text.len() > 200,
        project.len() > 128,
        state.len() > 24,
        !device.is_empty() && !valid_id(device),
        start > end,
        cursor > 9_007_199_254_740_991,
        ticket_cursor > 9_007_199_254_740_991,
    ]
    .contains(&true)
    {
        return Err(INVALID);
    }
    let mut messages: Vec<Value> = if params.get("messages").is_some_and(|v| v == "0") {
        Vec::new()
    } else {
        stmt(db,"SELECT seq,at,role,text,task_id AS taskId
        FROM pm_console_messages AS message WHERE desk=?1 AND seq<?2 AND at>=?3 AND at<=?4
          AND (?5='' OR instr(lower(text),lower(?5))>0)
          AND ((?6='' AND ?7='' AND ?8='') OR EXISTS (SELECT 1 FROM pm_console_tickets
             WHERE desk=message.desk AND task_id=message.task_id AND (?6='' OR project=?6) AND (?7='' OR state=?7) AND (?8='' OR device=?8)))
        ORDER BY seq DESC LIMIT 31",
        &[desk.into(),ms(cursor),ms(start),ms(end),text.into(),project.into(),state.into(),device.into()])?
        .all().await?.results()?
    };
    let more = messages.len() > PAGE;
    messages.truncate(PAGE);
    let previous = messages
        .last()
        .filter(|_| more)
        .and_then(|row| row["seq"].as_u64());
    let mut tickets: Vec<Value> = if params.get("tickets").is_some_and(|v| v == "0") {
        Vec::new()
    } else {
        stmt(
            db,
            "SELECT task_id AS taskId,updated AS updatedAt,project,device,state,objective
        FROM pm_console_tickets WHERE desk=? AND updated>=? AND updated<=?
            AND (?4='' OR instr(lower(objective),lower(?4))>0)
            AND (?5='' OR project=?5) AND (?6='' OR state=?6) AND (?7='' OR device=?7)
            AND (?8='' OR updated<?9 OR (updated=?9 AND task_id<?8))
        ORDER BY updated DESC,task_id DESC LIMIT 31",
            &[
                desk.into(),
                ms(start),
                ms(end),
                text.into(),
                project.into(),
                state.into(),
                device.into(),
                ticket_id.map_or("", String::as_str).into(),
                ms(ticket_cursor),
            ],
        )?
        .all()
        .await?
        .results()?
    };
    let ticket_more = tickets.len() > PAGE;
    tickets.truncate(PAGE);
    let ticket_previous = tickets
        .last()
        .filter(|_| ticket_more)
        .map(|row| json!({"updatedAt":row["updatedAt"],"taskId":row["taskId"]}));
    json(
        json!({"version":1,"revision":revision,"messages":messages,"tickets":tickets,"before":previous,"ticketBefore":ticket_previous}),
    )
}

pub(super) async fn export(db: &D1Database, desk: &str, req: &Request) -> Api {
    let params = query(req)?;
    let before = number(&params, "before", 9_007_199_254_740_991)?;
    let mut rows: Vec<Value> = stmt(
        db,
        "SELECT seq,at,role,text,task_id AS taskId FROM pm_console_messages
        WHERE desk=? AND seq<? ORDER BY seq DESC LIMIT 501",
        &[desk.into(), ms(before)],
    )?
    .all()
    .await?
    .results()?;
    let more = rows.len() > 500;
    rows.truncate(500);
    let cursor = rows
        .last()
        .filter(|_| more)
        .and_then(|row| row["seq"].as_u64());
    let mut result = json(json!({"version":1,"messages":rows,"before":cursor}))?;
    result.headers_mut().set(
        "Content-Disposition",
        "attachment; filename=kiana-pm-history.json",
    )?;
    Ok(result)
}

pub(super) async fn detail(db: &D1Database, desk: &str, id: &str, revision: u64) -> Api {
    if !operation_id(id) {
        return Err(NOT_FOUND);
    }
    let stored: Value = one(
        db,
        "SELECT payload FROM pm_console_tickets WHERE desk=? AND task_id=?",
        &[desk.into(), id.into()],
    )
    .await?
    .ok_or(NOT_FOUND)?;
    let mut ticket: Value = serde_json::from_str(stored["payload"].as_str().ok_or(INVALID)?)?;
    if let Some(row) = ticket.as_object_mut() {
        row.remove("answered");
        row.remove("receiptReceivedAt");
        row.remove("historyExcluded");
    }
    if ticket["manualReview"].is_object() {
        ticket["manualReview"]["executorChecked"] = json!(false);
        ticket["manualReview"]["executorNote"] = json!("没有本次运行及产物的设备复查证据");
    }
    let timeline: Vec<Value> = stmt(
        db,
        "SELECT ordinal,at,kind,device,detail FROM pm_console_timeline
        WHERE desk=? AND task_id=? ORDER BY ordinal LIMIT 200",
        &[desk.into(), id.into()],
    )?
    .all()
    .await?
    .results()?;
    let approvals: Vec<Value> = stmt(db,
        "SELECT request_id AS requestId,decided_at AS decidedAt,actor_kind AS actorKind,
        actor_device AS actorDevice,executor_device AS executorDevice,tool,outcome
        FROM pm_console_approval_decisions WHERE desk=? AND task_id=? ORDER BY decided_at,request_id LIMIT 100",
        &[desk.into(),id.into()])?.all().await?.results()?;
    let parent: Option<Value> = one(
        db,
        "SELECT parent_id AS taskId FROM pm_console_redispatch
        WHERE desk=? AND child_id=?",
        &[desk.into(), id.into()],
    )
    .await?;
    let children: Vec<Value> = stmt(
        db,
        "SELECT child_id AS taskId FROM pm_console_redispatch
        WHERE desk=? AND parent_id=? ORDER BY child_id DESC LIMIT 30",
        &[desk.into(), id.into()],
    )?
    .all()
    .await?
    .results()?;
    json(
        json!({"ticket":ticket,"revision":revision,"timeline":timeline,"approvalHistory":approvals,"redispatchedFrom":parent,"redispatchedTo":children}),
    )
}
