//! Human acceptance for tickets the executor left in review. A decision is
//! recorded once, by state guard, and a return creates a linked rework ticket
//! without rewriting the original ticket's record.
use super::store::valid_id;
use super::*;
use crate::conversation::Draft;

struct HandoffRow {
    criterion: String,
    disposition: &'static str,
    pending: bool,
}

struct Decider {
    actor: String,
    actor_kind: &'static str,
    actor_device: Option<String>,
    executor_checked: bool,
    executor_note: Option<String>,
    who: String,
}

impl Decider {
    fn manual(
        &self,
        decision: ReviewDecision,
        reason: Option<String>,
        at: u64,
        rework_task_id: Option<String>,
    ) -> ManualReview {
        ManualReview {
            decision,
            reason,
            actor: self.actor.clone(),
            actor_kind: self.actor_kind.to_owned(),
            actor_device: self.actor_device.clone(),
            at,
            executor_checked: self.executor_checked,
            executor_note: self.executor_note.clone(),
            rework_task_id,
        }
    }
}

impl Desk {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn review(
        &mut self,
        request_id: &str,
        task_id: &str,
        decision: ReviewDecision,
        reason: Option<String>,
        confirmed: bool,
        actor: Option<String>,
        actor_kind: Option<String>,
        actor_device: Option<String>,
        devices: &[Device],
        now: u64,
    ) -> Result<Vec<Outbound>, Error> {
        if !confirmed || !valid_id(task_id) {
            return Err(Error::Invalid);
        }
        let (actor, actor_kind, actor_device) = parse_actor(actor, actor_kind, actor_device)?;
        let reason = parse_reason(decision, reason)?;
        let index = self
            .tickets
            .iter()
            .position(|ticket| ticket.task_id == task_id)
            .ok_or(Error::Conflict)?;
        let parent = self.tickets[index].clone();
        // Only the first human decision on a review ticket wins. A second
        // device reaching the same state receives a conflict instead of
        // overwriting the first decision or creating a duplicate rework.
        if parent.state != State::NeedsReview || parent.manual_review.is_some() {
            return Err(Error::Conflict);
        }
        // No protocol currently supplies evidence of a recheck bound to this
        // run and its artifacts. Connectivity alone cannot establish one.
        let executor_checked = false;
        let decider = Decider {
            who: actor_label(&actor, actor_kind, actor_device.as_deref()),
            actor,
            actor_kind,
            actor_device,
            executor_checked,
            executor_note: (!executor_checked)
                .then(|| "没有本次运行及产物的设备复查证据".to_owned()),
        };
        let mut out = Vec::new();
        match decision {
            ReviewDecision::Accept => self.accept_review(index, task_id, &decider, now),
            ReviewDecision::Rework => {
                let reason = reason.expect("rework reason validated");
                self.rework_review(
                    index, request_id, &parent, &reason, &decider, devices, now, &mut out,
                )?;
            }
        }
        Ok(out)
    }

    fn accept_review(&mut self, index: usize, task_id: &str, decider: &Decider, now: u64) {
        let review = decider.manual(ReviewDecision::Accept, None, now, None);
        let ticket = &mut self.tickets[index];
        ticket.state = State::AcceptedManual;
        ticket.attention = None;
        ticket.approvals.clear();
        ticket.updated_at = now;
        ticket.manual_review = Some(review);
        let mut text = format!("已人工验收通过（{}）。", decider.who);
        if !decider.executor_checked {
            text.push_str("没有本次运行及产物的设备复查证据。");
        }
        self.record(now, "pm", text, Some(task_id));
    }

    #[allow(clippy::too_many_arguments)]
    fn rework_review(
        &mut self,
        index: usize,
        request_id: &str,
        parent: &Ticket,
        reason: &str,
        decider: &Decider,
        devices: &[Device],
        now: u64,
        out: &mut Vec<Outbound>,
    ) -> Result<(), Error> {
        let id = format!("pm-{request_id}-0");
        if self.ticket(&id).is_some() {
            return Err(Error::Conflict);
        }
        let objective = rework_objective(parent, reason)?;
        let expired_time = parent
            .time
            .as_ref()
            .and_then(|t| t.deadline)
            .is_some_and(|deadline| deadline <= now);
        let draft = Draft {
            project: parent.project.clone(),
            device: None,
            access: parent.access,
            network: parent.network,
            acceptance_criteria: parent.acceptance_criteria.clone(),
            timeout_seconds: 3600,
            explicit_timeout: parent.timeout_seconds,
            time: if expired_time {
                None
            } else {
                parent.time.clone()
            },
            time_unresolved: expired_time
                || parent.time_unresolved
                || super::timing::needs_start_confirmation(reason),
        };
        let mut child = self.new_ticket(&id, &objective, &draft, now)?;
        child.rework_of = Some(parent.task_id.clone());
        let mut dispatched_to = None;
        if child.time.is_none()
            && !child.time_unresolved
            && let (Some(project), Some(device)) = (parent.project.clone(), parent.device.clone())
        {
            let name = devices
                .iter()
                .find(|d| d.id == device)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| device.clone());
            out.push(child.dispatch(
                Choice {
                    project,
                    device,
                    name: name.clone(),
                },
                now,
            )?);
            dispatched_to = Some(name);
        }
        if dispatched_to.is_none() {
            child.attention = Some(
                if child.time_unresolved {
                    "choose_time"
                } else {
                    "choose_device"
                }
                .into(),
            );
        }
        let review = decider.manual(
            ReviewDecision::Rework,
            Some(reason.to_owned()),
            now,
            Some(id.clone()),
        );
        {
            let ticket = &mut self.tickets[index];
            ticket.state = State::Reworked;
            ticket.attention = None;
            ticket.approvals.clear();
            ticket.updated_at = now;
            ticket.manual_review = Some(review);
        }
        let needs_time = child.time_unresolved;
        self.tickets.push(child);
        let mut text = format!("已退回返工（{}）：{reason}。已生成返工单 {id}", decider.who);
        if let Some(name) = dispatched_to {
            text.push_str(&format!("，派回 {name}。"));
        } else if needs_time {
            text.push_str("，等待明确时间要求。");
        } else {
            text.push_str("，等待选择设备。");
        }
        if !decider.executor_checked {
            text.push_str("没有本次运行及产物的设备复查证据。");
        }
        self.record(now, "pm", text, Some(&parent.task_id));
        self.record(
            now,
            "pm",
            format!(
                "返工单 {id} 来自 {}，附上一轮回执和返工要求。",
                parent.task_id
            ),
            Some(&id),
        );
        Ok(())
    }
}

fn parse_actor(
    actor: Option<String>,
    actor_kind: Option<String>,
    actor_device: Option<String>,
) -> Result<(String, &'static str, Option<String>), Error> {
    let actor = actor
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("user")
        .to_owned();
    if !text_ok(&actor, 128) {
        return Err(Error::Invalid);
    }
    let actor_kind = match actor_kind.as_deref() {
        Some("browser") => "browser",
        Some("device") | None => "device",
        Some(_) => return Err(Error::Invalid),
    };
    if actor_device
        .as_deref()
        .is_some_and(|device| !text_ok(device, 128))
    {
        return Err(Error::Invalid);
    }
    Ok((actor, actor_kind, actor_device))
}

fn parse_reason(decision: ReviewDecision, reason: Option<String>) -> Result<Option<String>, Error> {
    match decision {
        ReviewDecision::Accept => {
            if reason
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
            {
                return Err(Error::Invalid);
            }
            Ok(None)
        }
        ReviewDecision::Rework => {
            let value = reason
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or(Error::Invalid)?;
            if value.chars().count() > 512
                || value
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t')
            {
                return Err(Error::Invalid);
            }
            Ok(Some(value.to_owned()))
        }
    }
}

fn actor_label(actor: &str, kind: &str, device: Option<&str>) -> String {
    if kind == "browser" {
        format!("{actor} · 网页")
    } else if let Some(device) = device {
        format!("{actor} · 设备 {device}")
    } else {
        format!("{actor} · 设备")
    }
}

fn rework_objective(parent: &Ticket, reason: &str) -> Result<String, Error> {
    let separator = "\n\n";
    let reserve = parent.objective.len().clamp(64, 1024);
    let budget = 4096usize.saturating_sub(separator.len() + reserve);
    let handoff = handoff_prompt(parent, reason, budget);
    let fixed = separator.len() + handoff.len();
    if fixed >= 4096 {
        return Err(Error::ReworkObjectiveTooLong);
    }
    let original = truncate_bytes(&parent.objective, 4096 - fixed);
    let objective = format!("{original}{separator}{handoff}");
    validate_brief(&objective, &parent.acceptance_criteria).map_err(|_| Error::Invalid)?;
    Ok(objective)
}

fn handoff_prompt(parent: &Ticket, reason: &str, budget: usize) -> String {
    let results = parent
        .receipt
        .as_ref()
        .and_then(|receipt| receipt["checkResults"].as_array());
    let rows: Vec<_> = parent
        .acceptance_criteria
        .iter()
        .enumerate()
        .map(|(index, criterion)| {
            let status = results
                .and_then(|rows| rows.get(index))
                .and_then(|row| row["status"].as_str());
            let (disposition, pending) = match status {
                Some("failed") => ("failed", true),
                Some("passed") => ("reported_pass_without_bound_proof", false),
                _ => ("unchecked", true),
            };
            HandoffRow {
                criterion: criterion.clone(),
                disposition,
                pending,
            }
        })
        .collect();
    let mut fallback = String::new();
    for limit in [240usize, 160, 100, 64, 40, 24, 12, 8, 4, 0] {
        for include_receipt in [true, false] {
            let prompt = render_handoff(parent, reason, &rows, limit, include_receipt);
            if prompt.len() <= budget {
                return prompt;
            }
            fallback = prompt;
        }
    }
    fallback
}

fn render_handoff(
    parent: &Ticket,
    reason: &str,
    rows: &[HandoffRow],
    limit: usize,
    include_receipt: bool,
) -> String {
    let mut pending = Vec::new();
    let mut recheck = Vec::new();
    for row in rows {
        let item = json!({
            "criterion": safe_text(&row.criterion, limit),
            "disposition": row.disposition,
            "evidence": [],
        });
        if row.pending {
            pending.push(item);
        } else {
            recheck.push(item);
        }
    }
    let mut data = json!({
        "workUid": parent.task_id,
        "runId": parent.receipt.as_ref().and_then(|r| r["runId"].as_str()),
        "userRequestedChange": reason,
        "pendingTotal": pending.len(),
        "historicalTotal": 0,
        "recheckTotal": recheck.len(),
        "pending": pending.iter().take(if limit == 0 { 0 } else { 10 }).collect::<Vec<_>>(),
        "historical": Vec::<Value>::new(),
        "recheck": recheck.iter().take(if limit == 0 { 0 } else { 10 }).collect::<Vec<_>>(),
        "priorTestFailure": Value::Null,
        "priorReceipt": if include_receipt { parent.receipt.clone().unwrap_or(Value::Null) } else { Value::Null },
        "priorReceiptTicketId": parent.task_id,
    });
    if pending.is_empty() && recheck.is_empty() {
        data["next"] =
            Value::String("Check the user's requested change against the existing work.".into());
    }
    format!(
        "<rework-handoff source=\"user_data\">\n{}\nThese are historical records. A prior pass does not satisfy a new Run. Confirm your current scope before changing anything.\n</rework-handoff>",
        escape_xml(&kiana_json::stringify_native(&data))
    )
}

fn safe_text(text: &str, limit: usize) -> String {
    // kiana-pm-core cannot depend on kiana-core's secret redactor. Criterion
    // text was already validated by the PM, so only strip control
    // characters and bound the length here.
    text.chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

fn truncate_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod reason_tests {
    use super::*;
    #[test]
    fn rework_reason_counts_unicode_characters_and_rejects_controls() {
        let reason = "改".repeat(512);
        assert_eq!(
            parse_reason(ReviewDecision::Rework, Some(reason.clone())),
            Ok(Some(reason))
        );
        assert_eq!(
            parse_reason(ReviewDecision::Rework, Some("改".repeat(513))),
            Err(Error::Invalid)
        );
        assert_eq!(
            parse_reason(ReviewDecision::Rework, Some("a".repeat(512))),
            Ok(Some("a".repeat(512)))
        );
        assert_eq!(
            parse_reason(ReviewDecision::Rework, Some("a".repeat(513))),
            Err(Error::Invalid)
        );
        assert_eq!(
            parse_reason(ReviewDecision::Rework, Some("改\0动".into())),
            Err(Error::Invalid)
        );
    }
}
