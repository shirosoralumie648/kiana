//! Conversation and dispatch planning. Alias mentions are hints, never
//! file paths. Plain messages default to a read-only request and an
//! unverifiable check requires a human, never an automatic pass.
use super::routing::mentions;
use super::timing::{
    has_time_words, has_wait_condition, needs_start_confirmation, time_expiry, valid_time,
};
use super::*;
use std::collections::BTreeSet;

pub(super) struct Draft {
    pub project: Option<String>,
    pub device: Option<String>,
    pub access: Access,
    pub network: bool,
    pub acceptance_criteria: Vec<String>,
    pub timeout_seconds: u32,
    pub explicit_timeout: Option<u32>,
    pub time: Option<TicketTime>,
    pub time_unresolved: bool,
}

impl Draft {
    fn steps<'a>(&self, text: &'a str) -> Vec<&'a str> {
        // Explicit @project lines can be handled independently.
        // A shared acceptance list always remains a single contract.
        let lines: Vec<_> = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if lines.len() > 1
            && lines.len() <= 4
            && lines.iter().all(|s| s.starts_with('@'))
            && self.project.is_none()
            && self.acceptance_criteria.is_empty()
        {
            lines
        } else {
            vec![text]
        }
    }

    fn route(
        &self,
        text: &str,
        devices: &[Device],
        preferences: &Preferences,
        history: &[Outcome],
    ) -> Result<(Option<String>, Result<Choice, &'static str>), Error> {
        let tagged: Vec<_> = text
            .split_whitespace()
            .filter_map(|word| word.strip_prefix('@'))
            .map(|s| {
                s.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                    .next()
                    .unwrap_or("")
            })
            .collect();
        let mut projects: BTreeSet<_> = devices
            .iter()
            .flat_map(|d| d.ceiling.projects.iter())
            .filter(|name| mentions(text, name))
            .map(String::as_str)
            .collect();
        projects.extend(tagged);
        let project = if let Some(alias) = self.project.as_deref() {
            Some(alias)
        } else if projects.len() > 1 {
            return Ok((None, Err("choose_project")));
        } else {
            projects.first().copied().or(preferences.project.as_deref())
        };
        if project.is_some_and(|p| !valid_alias(p))
            || self.device.as_deref().is_some_and(|d| !text_ok(d, 256))
        {
            return Err(Error::Invalid);
        }
        let mut named = devices
            .iter()
            .filter(|d| mentions(text, &d.name) || mentions(text, &d.id));
        let explicit = self
            .device
            .as_deref()
            .or_else(|| named.next().map(|d| d.id.as_str()));
        let chosen = if self.device.is_none() && named.next().is_some() {
            Err("choose_device")
        } else {
            select_with_history(
                devices,
                project,
                explicit,
                self.access,
                self.network,
                TaskKind::classify(text),
                history,
            )
        };
        Ok((project.map(str::to_owned), chosen))
    }
}

impl Desk {
    fn clear_history(&mut self, project: String, confirmed: bool, now: u64) -> Result<(), Error> {
        if !confirmed
            || !valid_alias(&project)
            || !self
                .tickets
                .iter()
                .any(|t| t.project.as_ref() == Some(&project))
        {
            return Err(Error::Invalid);
        }
        self.history_reset.insert(project.clone(), now);
        self.exclude_history(&project);
        self.record(
            now,
            "pm",
            format!("已清空 {project} 的设备推荐履历，保留原始派工和验收记录。"),
            None,
        );

        Ok(())
    }
    pub(super) fn command(
        &mut self,
        request: Request,
        devices: &[Device],
        now: u64,
        advice: Option<Advice>,
    ) -> Result<Vec<Outbound>, Error> {
        let mut out = Vec::new();
        match request.action {
            Action::Message {
                text,
                project,
                device,
                acceptance_criteria,
                access,
                network,
                timeout_seconds,
                time,
            } => {
                let draft = Draft {
                    project,
                    device,
                    acceptance_criteria,
                    access,
                    network,
                    timeout_seconds: timeout_seconds.unwrap_or(3600),
                    explicit_timeout: timeout_seconds,
                    // Structured advice assigns event conditions per task in execute_plan.
                    time_unresolved: time.is_none() && has_time_words(&text)
                        || advice.is_none() && has_wait_condition(&text),
                    time,
                };
                return self.command_message(&request.id, &text, draft, devices, now, advice);
            }
            Action::SetTime {
                task_id,
                time,
                confirmed,
            } => self.set_time(&task_id, time, confirmed, now)?,
            Action::Redispatch {
                task_id,
                objective,
                project,
                acceptance_criteria,
                access,
                network,
                confirmed,
            } => {
                self.redispatch(
                    &request.id,
                    &task_id,
                    objective,
                    project,
                    acceptance_criteria,
                    access,
                    network,
                    confirmed,
                    now,
                )?;
            }
            action @ Action::Choose { .. } => out.push(self.choose_action(action, devices, now)?),
            Action::ClearHistory { project, confirmed } => {
                self.clear_history(project, confirmed, now)?
            }
            Action::AutoRead { enabled } => self.preferences.auto_read = enabled,
            Action::Decide {
                task_id,
                request_id,
                instance_id,
                decision,
                reason,
                confirmed,
            } => out.push(self.decide(
                (&task_id, &request_id, &request.id, instance_id.as_deref()),
                decision,
                reason,
                confirmed,
                now,
            )?),
            Action::Review {
                task_id,
                decision,
                reason,
                confirmed,
                actor,
                actor_kind,
                actor_device,
            } => {
                out.extend(self.review(
                    &request.id,
                    &task_id,
                    decision,
                    reason,
                    confirmed,
                    actor,
                    actor_kind,
                    actor_device,
                    devices,
                    now,
                )?);
            }
            Action::Cancel { task_id } => {
                out.extend(self.cancel_ticket(&task_id, now)?);
            }
            Action::Model { model } => self.set_model(model)?,
            Action::Preferences { project } => {
                if project.as_deref().is_some_and(|name| !valid_alias(name)) {
                    return Err(Error::Invalid);
                }
                self.preferences.project = project;
            }
        }
        Ok(out)
    }

    fn set_model(&mut self, model: Option<String>) -> Result<(), Error> {
        if model
            .as_deref()
            .is_some_and(|m| !text_ok(m, 128) || m.chars().any(char::is_whitespace))
        {
            return Err(Error::Invalid);
        }
        self.preferences.model = model;
        self.preferences.model_disabled = self.preferences.model.is_none();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn redispatch(
        &mut self,
        request_id: &str,
        task_id: &str,
        objective: String,
        project: String,
        acceptance_criteria: Vec<String>,
        access: Access,
        network: bool,
        confirmed: bool,
        now: u64,
    ) -> Result<(), Error> {
        if !confirmed
            || !super::store::valid_id(task_id)
            || !valid_alias(&project)
            || network && access != Access::Execute
        {
            return Err(Error::Invalid);
        }
        let draft = Draft {
            project: Some(project),
            device: None,
            acceptance_criteria,
            access,
            network,
            timeout_seconds: 3600,
            explicit_timeout: None,
            time: None,
            time_unresolved: needs_start_confirmation(&objective)
                || self
                    .ticket(task_id)
                    .is_none_or(|t| t.time.is_some() || t.time_unresolved),
        };
        let id = format!("pm-{request_id}-0");
        let mut ticket = self.new_ticket(&id, &objective, &draft, now)?;
        let needs_criteria = ticket.attention.as_deref() == Some("needs_criteria");
        if ticket.time_unresolved {
            ticket.attention = Some("choose_time".into());
        } else if !needs_criteria {
            ticket.attention = Some("choose_device".into());
        }
        let notice = if ticket.time_unresolved {
            planner::explain("choose_time")
        } else if needs_criteria {
            planner::explain("needs_criteria")
        } else {
            "已建立新的工单，核对要求并选择设备后再派工。"
        };
        self.tickets.push(ticket);
        self.record(now, "pm", notice.into(), Some(&id));
        Ok(())
    }

    fn cancel_ticket(&mut self, task_id: &str, now: u64) -> Result<Vec<Outbound>, Error> {
        let mut out = Vec::new();
        let t = self.active(task_id, now)?;
        if let Some(device) = &t.device {
            out.push(Outbound {
                device: device.clone(),
                frame: Frame::TaskCancel {
                    task_id: task_id.to_owned(),
                },
            });
        }
        t.cancellation_requested_at = t.device.as_ref().map(|_| now);
        let notice = if t.cancellation_requested_at.is_some() {
            "已取消派工，执行端尚未确认。已执行的操作请在项目中核对。"
        } else {
            "已取消派工，尚未发送到执行设备。"
        };
        t.state = State::Cancelled;
        t.updated_at = now;
        t.approvals.clear();
        t.attention = None;
        self.record(now, "pm", notice.into(), Some(task_id));
        Ok(out)
    }

    fn command_message(
        &mut self,
        request_id: &str,
        text: &str,
        draft: Draft,
        devices: &[Device],
        now: u64,
        advice: Option<Advice>,
    ) -> Result<Vec<Outbound>, Error> {
        let text = text.trim();
        if !text_ok(text, 4096) {
            return Err(Error::Invalid);
        }
        self.record(now, "user", text.into(), None);
        if let Some(reply) = self.quick_reply(text, devices) {
            self.record(now, "pm", reply, None);
            return Ok(Vec::new());
        }
        if draft
            .time
            .as_ref()
            .is_some_and(|time| !valid_time(time, now))
            || !(30..=604800).contains(&draft.timeout_seconds)
            || draft.network && draft.access != Access::Execute
            || draft
                .project
                .as_deref()
                .is_some_and(|project| !valid_alias(project))
            || draft
                .device
                .as_deref()
                .is_some_and(|device| !text_ok(device, 256))
        {
            return Err(Error::Invalid);
        }
        if let Some(advice) = advice {
            return self.execute_plan(request_id, text, &draft, devices, now, advice);
        }
        let mut out = Vec::new();
        for (index, step) in draft.steps(text).into_iter().enumerate() {
            if let Some(job) = self.plan(
                &format!("pm-{request_id}-{index}"),
                step,
                &draft,
                devices,
                now,
            )? {
                out.push(job);
            }
        }
        Ok(out)
    }

    fn requires_confirmation(&self, task_id: &str) -> bool {
        self.ticket(task_id).is_some_and(|t| {
            t.time.is_some()
                || t.time_unresolved
                || t.plan.is_some()
                || t.acceptance_criteria.is_empty()
                || t.attention.as_deref() == Some("needs_criteria")
        })
    }

    fn choose_action(
        &mut self,
        action: Action,
        devices: &[Device],
        now: u64,
    ) -> Result<Outbound, Error> {
        let Action::Choose {
            task_id,
            device,
            project,
            confirmed,
            acceptance_criteria,
        } = action
        else {
            return Err(Error::Invalid);
        };
        if !confirmed && self.requires_confirmation(&task_id) {
            return Err(Error::Conflict);
        }
        self.choose(
            &task_id,
            &device,
            &project,
            &acceptance_criteria,
            devices,
            now,
        )
    }

    fn choose(
        &mut self,
        task_id: &str,
        device: &str,
        project: &str,
        extra_criteria: &[String],
        devices: &[Device],
        now: u64,
    ) -> Result<Outbound, Error> {
        let ticket = self.active(task_id, now)?;
        if ticket.device.is_some()
            || ticket.state != State::Queued
            || !ticket.candidate(project)
            || ticket.time.as_ref().is_some_and(|time| {
                time.earliest_start.is_some_and(|start| now < start)
                    || time.deadline.is_some_and(|deadline| now >= deadline)
            })
        {
            return Err(Error::Conflict);
        }
        if ticket.attention.as_deref() == Some("needs_criteria")
            || ticket.acceptance_criteria.is_empty()
        {
            validate_brief(&ticket.objective, extra_criteria).map_err(|_| Error::Invalid)?;
            ticket.acceptance_criteria = extra_criteria.to_vec();
        } else if !extra_criteria.is_empty() {
            return Err(Error::Conflict);
        }
        let choice = select(
            devices,
            Some(project),
            Some(device),
            ticket.access,
            ticket.network,
        )
        .map_err(|_| Error::Conflict)?;
        let name = choice.name.clone();
        let timed = ticket.time.is_some();
        let dispatch = ticket.dispatch(choice, now)?;
        self.record(
            now,
            "pm",
            if timed {
                format!("已将 {project} 交给 {name}，等待接单。时间任务的预算与耗时尚未证实。")
            } else {
                format!("已将 {project} 交给 {name}，等待接单。")
            },
            Some(task_id),
        );
        Ok(dispatch)
    }

    pub(super) fn quick_reply(&self, text: &str, devices: &[Device]) -> Option<String> {
        match text.trim_end_matches(['。','？','?','！','!']).to_ascii_lowercase().as_str(){
            "你好"|"hello"|"hi"|"帮助"|"/help"=>Some("告诉我项目和验收条件，例如「@gallery 请检查 README.md 是否存在」。多项工作可以分行写，每行以 @项目名 开头。".into()),
            "进度"|"查看进度"|"现在进度怎么样"|"status"|"/status"|"进行中"=>{
                let english=matches!(text.trim_end_matches(['。','？','?','！','!']).to_ascii_lowercase().as_str(),"status"|"/status");
                Some(super::progress::reply(&self.tickets, english))
            }
            "有哪些项目"|"项目列表"|"/projects"=>{
                let labels=devices.iter().filter(|d|d.online).flat_map(|d|d.ceiling.projects.iter().cloned()).collect::<BTreeSet<_>>();
                Some(if labels.is_empty(){"目前没有在线项目。".into()}else{format!("在线项目有 {}。",labels.into_iter().take(30).collect::<Vec<_>>().join("、"))})
            }
            _=>None
        }
    }

    pub(super) fn new_ticket(
        &self,
        id: &str,
        text: &str,
        draft: &Draft,
        now: u64,
    ) -> Result<Ticket, Error> {
        if self.ticket(id).is_some() {
            return Err(Error::Conflict);
        }
        if self.tickets.iter().filter(|t| t.state.active()).count() >= 12 {
            return Err(Error::Full);
        }
        let needs_criteria = draft.acceptance_criteria.is_empty()
            && super::criteria::needs_explicit_criteria(draft.access, text);
        let checks = if draft.acceptance_criteria.is_empty() {
            if needs_criteria {
                Vec::new()
            } else {
                vec![super::criteria::default_check(text)]
            }
        } else {
            draft.acceptance_criteria.clone()
        };
        if checks.is_empty() {
            if !text_ok(text, 4096) {
                return Err(Error::Invalid);
            }
        } else {
            validate_brief(text, &checks).map_err(|_| Error::Invalid)?;
        }
        Ok(Ticket {
            task_id: id.into(),
            project: draft.project.clone(),
            plan: None,
            device: None,
            objective: text.into(),
            acceptance_criteria: checks,
            access: draft.access,
            network: draft.network,
            state: State::Queued,
            attention: needs_criteria.then(|| "needs_criteria".into()),
            time: draft.time.clone(),
            time_unresolved: draft.time_unresolved,
            timeout_seconds: draft.explicit_timeout,
            expires_at: if draft.time_unresolved {
                now.saturating_add(7 * 86_400_000)
            } else {
                time_expiry(draft.time.as_ref(), now, draft.explicit_timeout)
            },
            updated_at: now,
            ticket_id: None,
            approvals: Vec::new(),
            receipt: None,
            receipt_received_at: None,
            history_excluded: false,
            reason_code: None,
            reason: None,
            cancellation_requested_at: None,
            late_result: None,
            manual_review: None,
            rework_of: None,
            answered: Vec::new(),
            pending_approvals: Vec::new(),
            uncertain_approvals: Vec::new(),
            approval_receipts: Vec::new(),
        })
    }

    fn plan(
        &mut self,
        id: &str,
        text: &str,
        draft: &Draft,
        devices: &[Device],
        now: u64,
    ) -> Result<Option<Outbound>, Error> {
        let mut ticket = self.new_ticket(id, text, draft, now)?;
        let (project, selected) =
            draft.route(text, devices, &self.preferences, &self.outcomes())?;
        ticket.project = project;
        if self.defer_for_time(&mut ticket, &selected, now, id) {
            self.tickets.push(ticket);
            return Ok(None);
        }
        if ticket.attention.as_deref() == Some("needs_criteria") {
            self.record(
                now,
                "pm",
                planner::explain("needs_criteria").into(),
                Some(id),
            );
            self.tickets.push(ticket);
            return Ok(None);
        }
        let (reply, out) = match selected {
            Ok(choice) => {
                let info = format!("已将 {} 交给 {}，等待接单。", choice.project, choice.name);
                (info, Some(ticket.dispatch(choice, now)?))
            }
            Err(reason) => {
                ticket.attention = Some(reason.into());
                let message = planner::explain(reason);
                (message.into(), None)
            }
        };
        self.record(now, "pm", reply, Some(id));
        self.tickets.push(ticket);
        Ok(out)
    }
}
