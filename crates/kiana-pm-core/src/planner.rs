//! Convert one model-supplied brief into a constrained Work ticket. Decisions
//! always use current authenticated registrations, even after slow inference.
use super::*;
use crate::conversation::Draft;
use std::collections::BTreeSet;

const CONFIRM_START: &str = "请核对时间要求，确认开始条件已满足后再选择设备并手动派工。";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanReview {
    pub reason: String,
    pub suggested_device: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_projects: Vec<String>,
    /// Keep the host's explanation even after a user chooses a replacement.
    pub routing_note: String,
}

pub(super) fn explain(reason: &str) -> &'static str {
    match reason {
        "choose_time" => "请先明确最早开始或交付截止时间及其时区。",
        "confirm_dispatch" => "请核对目标、权限和验收条件，确认后才会派工。",
        "choose_project" => "有多个项目符合要求，请选择项目和设备。",
        "needs_criteria" => {
            "写入或执行类工单需要明确的验收标准才能自动验收。请补充 1–8 条验收条件（例如 file:README.md exists，或执行成功并回答时可用 run_answered:non_empty），确认后再派工。"
        }
        "choose_device" => "有多台设备符合要求，请选择一台。",
        "device_unavailable" => "指定的设备不可用或权限不足，请重新选择。",
        "suggestion_offline" => "建议的设备已离线，未派工。请重新选择。",
        "suggestion_unknown" => "建议的设备没有登记，未派工。请重新选择。",
        "suggestion_project" => "建议的设备未登记这个项目，未派工。请核对项目和设备。",
        "suggestion_permissions" => "建议的设备权限不足，未派工。请核对执行者的权限上限。",
        "unknown_project" => "没有登记这个项目，未派工。请核对项目别名。",
        "project_conflict" => "模型建议与指定的项目不一致，未派工。请核对后选择。",
        _ => "没有可接单的设备，请核对项目登记、在线状态和权限上限。",
    }
}

fn mentioned<'a>(text: &str, names: impl Iterator<Item = &'a String>) -> BTreeSet<String> {
    names
        .filter(|n| routing::mentions(text, n))
        .cloned()
        .collect()
}

fn proposed_device(
    devices: &[Device],
    draft: &Draft,
    suggested: Option<&str>,
    kind: TaskKind,
    history: &[Outcome],
) -> Result<Choice, &'static str> {
    let project = draft.project.as_deref();
    let scoped = select_with_history(
        devices,
        project,
        draft.device.as_deref(),
        draft.access,
        draft.network,
        kind,
        history,
    );
    // A model suggestion is advisory. Override it only if authenticated
    // history disambiguated a choice that the ordinary rules could not make.
    if scoped.is_ok()
        && draft.device.is_none()
        && suggested.is_some()
        && matches!(
            select(devices, project, None, draft.access, draft.network),
            Err("choose_device")
        )
    {
        return scoped;
    }
    if let Some(device) = suggested.filter(|_| draft.device.is_none()) {
        let requested = devices.iter().find(|d| d.id == device);
        let matched = if let Some(target) = requested {
            target
        } else {
            let mut names = devices.iter().filter(|d| d.name == device);
            let first = names.next().ok_or("suggestion_unknown")?;
            if names.next().is_some() {
                return Err("choose_device");
            }
            first
        };
        if !matched.online {
            return Err("suggestion_offline");
        }
        if project.is_some_and(|p| !matched.ceiling.projects.iter().any(|name| name == p)) {
            return Err("suggestion_project");
        }
        if !matched.permits(draft.access, draft.network) {
            return Err("suggestion_permissions");
        }
        return select(
            devices,
            project,
            Some(&matched.id),
            draft.access,
            draft.network,
        );
    }
    scoped
}

impl Draft {
    fn subtask(&self, task: &WorkProposal, waits_for_confirmation: bool) -> Self {
        let access = match (self.access, task.access.unwrap_or_default()) {
            (Access::Execute, _) | (_, Access::Execute) => Access::Execute,
            (Access::Write, _) | (_, Access::Write) => Access::Write,
            _ => Access::Read,
        };
        Self {
            project: self.project.clone(),
            device: self.device.clone(),
            access,
            network: self.network || task.network,
            timeout_seconds: self.timeout_seconds,
            explicit_timeout: self.explicit_timeout,
            time: self.time.clone(),
            time_unresolved: self.time_unresolved
                || waits_for_confirmation
                || (self.time.is_none() && super::timing::has_time_words(&task.objective)),
            acceptance_criteria: task.acceptance_criteria.clone(),
        }
    }

    fn resolve(
        &mut self,
        task: &WorkProposal,
        text: &str,
        devices: &[Device],
        candidates: &mut Vec<String>,
        history: &[Outcome],
    ) -> Result<Choice, &'static str> {
        let projects = || {
            devices
                .iter()
                .flat_map(|d| d.ceiling.projects.iter())
                .filter(|p| valid_alias(p))
        };
        let requested = mentioned(text, projects());
        let scoped = mentioned(&task.objective, projects());
        let named = if requested.len() == 1 {
            &requested
        } else {
            &scoped
        };
        if self.project.is_none() {
            if requested.len() == 1 || named.len() == 1 && task.candidate_projects.is_empty() {
                self.project = named.first().cloned();
            } else {
                let mut aliases: BTreeSet<_> = task.candidate_projects.iter().cloned().collect();
                aliases.extend(named.iter().cloned());
                if !task.project.is_empty() {
                    aliases.insert(task.project.clone());
                }
                if aliases.len() > 1 {
                    *candidates = aliases.into_iter().collect();
                    return Err("choose_project");
                }
                self.project = aliases.pop_first();
            }
        }
        if let Some(alias) = &self.project {
            if !task.project.is_empty() && &task.project != alias
                || !requested.is_empty() && !requested.contains(alias)
            {
                return Err("project_conflict");
            }
            if !projects().any(|p| p == alias) {
                return Err("unknown_project");
            }
        }
        if self.device.is_none() {
            let mut named = devices
                .iter()
                .filter(|d| routing::mentions(text, &d.id) || routing::mentions(text, &d.name));
            if let Some(d) = named.next() {
                if named.next().is_some() {
                    return Err("choose_device");
                }
                self.device = Some(d.id.clone());
            }
        }
        proposed_device(
            devices,
            self,
            task.device.as_deref(),
            TaskKind::classify(&task.objective),
            history,
        )
    }
}

impl PlanReview {
    fn for_task(
        task: WorkProposal,
        part: &Draft,
        selected: &Result<Choice, &'static str>,
        candidates: Vec<String>,
        waits_for_confirmation: bool,
    ) -> Self {
        let explanation = match selected {
            Ok(choice)
                if part.device.is_some()
                    && task
                        .device
                        .as_deref()
                        .is_some_and(|d| d != choice.device && d != choice.name) =>
            {
                "已忽略模型建议的设备，优先采用你指定的设备。".to_owned()
            }
            Ok(choice) => format!("已核对 {} 的项目登记和权限。", choice.name),
            Err(code) => explain(code).to_owned(),
        };
        Self {
            reason: task.reason.unwrap_or_default(),
            candidate_projects: candidates,
            routing_note: if waits_for_confirmation {
                format!("{explanation} {CONFIRM_START}")
            } else {
                explanation
            },
            suggested_device: None,
        }
    }
}

impl Desk {
    pub(super) fn execute_plan(
        &mut self,
        id: &str,
        text: &str,
        draft: &Draft,
        devices: &[Device],
        now: u64,
        advice: Advice,
    ) -> Result<Vec<Outbound>, Error> {
        let mut out = Vec::new();
        let tasks = match advice {
            Advice::Reply { text: answer } => {
                self.record(now, "pm", answer, None);
                return Ok(out);
            }
            Advice::Plan { tasks } => tasks,
            Advice::Dispatch {
                acceptance_criteria,
            } => vec![WorkProposal {
                project: draft
                    .project
                    .clone()
                    .or_else(|| self.preferences.project.clone())
                    .unwrap_or_default(),
                objective: text.into(),
                access: Some(draft.access),
                network: draft.network,
                acceptance_criteria,
                reason: Some("规划模型建议了验收条件。".into()),
                after: vec![],
                device: None,
                candidate_projects: vec![],
            }],
        };
        let history = self.outcomes();
        // A planner may omit the user's condition when rewriting the objective.
        // If it identified dependent tasks, keep independent siblings dispatchable.
        let unassigned_wait = timing::has_wait_condition(text)
            && !tasks.iter().any(WorkProposal::waits_for_confirmation);
        for (index, task) in tasks.into_iter().enumerate() {
            let waits_for_confirmation = unassigned_wait
                || task.waits_for_confirmation()
                || timing::has_wait_condition(&task.objective);
            let mut part = draft.subtask(&task, waits_for_confirmation);
            let mut candidates = Vec::new();
            let selected = part.resolve(&task, text, devices, &mut candidates, &history);
            let task_id = format!("pm-{id}-{index}");
            let mut ticket = self.new_ticket(&task_id, &task.objective, &part, now)?;
            let mut review =
                PlanReview::for_task(task, &part, &selected, candidates, waits_for_confirmation);
            let message = match selected {
                Ok(choice) => {
                    ticket.project = Some(choice.project.clone());
                    review.suggested_device = Some(choice.device.clone());
                    if self.preferences.auto_read
                        && ticket.time.is_none()
                        && !ticket.time_unresolved
                        && ticket.access == Access::Read
                        && !ticket.network
                    {
                        let message =
                            format!("已将 {} 的只读工单交给 {}。", choice.project, choice.name);
                        out.push(ticket.dispatch(choice, now)?);
                        message
                    } else {
                        ticket.attention = Some(
                            if ticket.time_unresolved {
                                "choose_time"
                            } else {
                                "confirm_dispatch"
                            }
                            .into(),
                        );
                        format!(
                            "{} · {} · {} {}",
                            choice.project,
                            choice.name,
                            ticket.objective,
                            if waits_for_confirmation {
                                CONFIRM_START
                            } else if ticket.time_unresolved {
                                explain("choose_time")
                            } else if ticket.time.is_some() {
                                "时间要求已保存；定点自动派发尚不可用，预算和耗时尚未证实，请到时间后手动确认。"
                            } else {
                                explain("confirm_dispatch")
                            }
                        )
                    }
                }
                Err(reason) => {
                    let attention = if ticket.time_unresolved {
                        "choose_time"
                    } else {
                        reason
                    };
                    ticket.attention = Some(attention.into());
                    let notice = if waits_for_confirmation {
                        &review.routing_note
                    } else {
                        explain(attention)
                    };
                    format!("{} · {notice}", ticket.objective)
                }
            };
            ticket.plan = Some(review);
            self.record(now, "pm", message, Some(&task_id));
            self.tickets.push(ticket);
        }
        Ok(out)
    }
}

impl Ticket {
    pub(super) fn candidate(&self, alias: &str) -> bool {
        self.project.as_deref().is_none_or(|p| p == alias)
            && self.plan.as_ref().is_none_or(|p| {
                p.candidate_projects.is_empty() || p.candidate_projects.iter().any(|s| s == alias)
            })
    }
    pub(super) fn choices(&self, devices: &[Device]) -> Vec<Choice> {
        let mut options =
            routing::choices(devices, self.project.as_deref(), self.access, self.network);
        options.retain(|c| self.candidate(&c.project));
        if let Some(preferred) = self.plan.as_ref().and_then(|p| p.suggested_device.as_ref()) {
            options.sort_by_key(|c| &c.device != preferred);
        }
        options
    }
}
