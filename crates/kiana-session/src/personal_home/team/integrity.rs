//! Cross-record checks before a recovered run is allowed to feed a worker.
use super::*;

fn uuid(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok_and(|id| !id.is_nil() && id.to_string() == s)
}

impl Run {
    pub(super) fn validate_stage(&self, i: usize) -> Result<()> {
        let spec = &self.flow.steps[i];
        let s = &self.stages[i];
        let role = self.role(i)?;
        let project = !spec.project.is_empty();
        let active = matches!(
            s.phase,
            Phase::Working | Phase::Project | Phase::Done | Phase::Review | Phase::Failed
        );
        ensure(
            s.id == spec.id
                && s.attempt <= MAX_ATTEMPTS
                && (s.phase != Phase::Queued
                    || s.attempt < MAX_ATTEMPTS && s.started.is_none() && s.ticket.is_none())
                && (s.phase != Phase::Working || !project)
                && (s.phase != Phase::Project || project)
                && (s.phase != Phase::Cancelled || self.cancelled)
                && (!self.cancelled || matches!(s.phase, Phase::Cancelled | Phase::Done))
                && (s.feedback.is_empty() || text(&s.feedback, 4096))
                && s.problem.len() <= 1024
                && s.ticket.as_deref().is_none_or(|id| project && uuid(id)),
            "团队步骤状态无效。",
        )?;
        if active {
            ensure(
                s.attempt > 0
                    && s.started.is_some()
                    && s.ticket.is_some() == project
                    && spec.after.iter().all(|id| {
                        self.stages
                            .iter()
                            .any(|x| x.id == *id && x.phase == Phase::Done)
                    }),
                "步骤的上游、尝试或项目派工状态无效。",
            )?;
        }
        let mut previous = 0;
        for (n, d) in s.deliveries.iter().enumerate() {
            let current = !d.superseded;
            ensure(
                d.attempt > previous
                    && d.attempt <= s.attempt
                    && d.author == role.name
                    && text(&d.text, MAX_TEXT)
                    && d.edited
                        .as_deref()
                        .is_none_or(|body| !project && text(body, MAX_TEXT))
                    && if project {
                        d.decision == "accepted" && d.ticket.as_deref().is_some_and(uuid)
                    } else {
                        d.ticket.is_none()
                            && if spec.return_to.is_empty() {
                                d.decision == "draft"
                            } else {
                                matches!(d.decision.as_str(), "revise" | "pass")
                            }
                    },
                "步骤产物与成员或版本不匹配。",
            )?;
            if current {
                ensure(
                    n + 1 == s.deliveries.len()
                        && d.attempt == s.attempt
                        && s.ticket == d.ticket
                        && matches!(s.phase, Phase::Done | Phase::Review | Phase::Cancelled),
                    "不可引用已失效的步骤版本。",
                )?;
            }
            previous = d.attempt;
        }
        if matches!(s.phase, Phase::Review | Phase::Done) {
            let d = s.output().ok_or("步骤缺少当前版本。")?;
            ensure(
                match s.phase {
                    Phase::Review => d.edited.is_none() && (spec.review || d.decision == "revise"),
                    Phase::Done => d.decision != "revise" || d.edited.is_some(),
                    _ => false,
                },
                "审核结论与当前版本不匹配。",
            )?;
        }
        Ok(())
    }
}

impl Board {
    pub(super) fn validate_turn(&self, t: &Turn) -> Result<()> {
        let valid_person = if t.team.is_empty() {
            t.role == "pm" && t.configure
        } else {
            let team = self.team(&t.team)?;
            t.role == "pm" || team.role(&t.role).is_ok()
        };
        if let Some(parent) = &t.refines {
            ensure(
                parent != &t.id
                    && definition::slug(parent)
                    && matches!(
                        t.planning,
                        Some(PlanningScope::Create | PlanningScope::Package { .. })
                    ),
                "只有组队和工作包分工可以补充条件。",
            )?;
        }
        if let Some(scope) = &t.planning {
            let valid = match scope {
                PlanningScope::Create => t.team.is_empty(),
                PlanningScope::Checkpoint { run, step } => {
                    t.proposal.is_none()
                        && self
                            .run(run)
                            .is_ok_and(|r| r.team == t.team && r.index(step).is_ok())
                }
                PlanningScope::Package { flow, step } => {
                    !t.team.is_empty() && definition::slug(flow) && definition::slug(step)
                }
            };
            ensure(
                valid && t.role == "pm" && t.configure,
                "无效的团队规划委托。",
            )?;
        }
        ensure(
            valid_person
                && t.key.len() == 64
                && t.key.bytes().all(|b| b.is_ascii_hexdigit())
                && t.answer.len() <= MAX_TEXT
                && (t.state != TurnState::Done || text(&t.answer, MAX_TEXT))
                && t.proposal.as_ref().is_none_or(|p| {
                    t.configure
                        && t.state == TurnState::Done
                        && (t.team.is_empty() || p.id == t.team)
                })
                && t.suggestion.as_ref().is_none_or(|s| {
                    !t.configure
                        && t.role == "pm"
                        && t.state == TurnState::Done
                        && s.valid(self.team(&t.team).ok())
                }),
            "成员对话、建议或所属团队无效。",
        )?;
        if let Some(p) = &t.proposal {
            p.validate()?;
        }
        Ok(())
    }
}
